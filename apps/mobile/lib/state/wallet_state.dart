// lib/state/wallet_state.dart
import 'dart:convert';

import 'package:flutter/material.dart';

import '../core/api_client.dart';
import '../core/currency.dart';
import '../engine/pay_engine.dart';
import '../models/allowance.dart';
import '../models/api_models.dart';
import '../models/qr_payload.dart';
import '../models/transaction.dart';
import '../services/auth_service.dart';
import '../services/database.dart';
import '../services/device_signer.dart';
import '../services/device_service.dart';
import '../services/wallet_service.dart';

/// Application state: auth, wallet, allowances, transactions, device identity.
///
/// Wires together the OFPAY backend REST API, the payment engine (FFI),
/// secure storage, and SQLite local database.
class WalletState extends ChangeNotifier {
  final AuthService? authService;
  final WalletService? walletService;
  final DeviceService? deviceService;
  final DeviceSigner? deviceSigner;
  final PayEngine? engine;
  final OfpayDatabase? database;

  bool get _useApi => authService != null && walletService != null;
  bool get _useEngine => engine != null;

  // --- Identity -----------------------------------------------------------
  String? _userId;
  String? _walletId;
  String _userName = 'Kwame Mensah';
  String _userEmail = 'kwame@example.com';
  String _deviceId = '';

  String? get userId => _userId;
  String? get walletId => _walletId;
  String get userName => _userName;
  String get userEmail => _userEmail;
  String get deviceId => _deviceId;

  // --- Auth ---------------------------------------------------------------
  bool _isSignedIn = false;
  bool _isLoading = false;
  String? _error;

  bool get isSignedIn => _isSignedIn;
  bool get isLoading => _isLoading;
  String? get error => _error;

  // --- Wallet balance -----------------------------------------------------
  Pesewas _walletBalance = Pesewas.zero;

  Pesewas get walletBalance => _walletBalance;

  // --- Allowance ----------------------------------------------------------
  OfflineAllowance _allowance = OfflineAllowance(
    id: '',
    maxAmount: Pesewas.zero,
    spentAmount: Pesewas.zero,
    expiry: DateTime.now(),
    deviceId: '',
  );

  OfflineAllowance get allowance => _allowance;

  bool get isExpired => _allowance.isExpired;

  // --- Transactions -------------------------------------------------------
  final List<Transaction> _transactions = [];
  final Set<String> _seenTransactionIds = {
    'tx_91b2e04d0001',
    'tx_82c1f92a0002',
    'tx_73d4a13b0003',
    'tx_64e5b24c0004',
  };

  List<Transaction> get transactions => List.unmodifiable(_transactions);

  WalletState({
    this.authService,
    this.walletService,
    this.deviceService,
    this.deviceSigner,
    this.engine,
    this.database,
  });

  // -----------------------------------------------------------------------
  // Auth
  // -----------------------------------------------------------------------

  Future<bool> restoreSession() async {
    if (!_useApi) return false;
    return authService!.restoreSession();
  }

  Future<void> register({
    required String phoneE164,
    required String password,
    String? displayName,
  }) async {
    if (!_useApi) {
      _isSignedIn = true;
      _userId = 'user_sim';
      _walletId = 'w_sim';
      _deviceId = 'dev_sim';
      notifyListeners();
      return;
    }
    _setLoading(true);
    _error = null;
    try {
      final response = await authService!.register(
        phoneE164: phoneE164,
        password: password,
        displayName: displayName,
      );
      _userId = response.userId;
      _walletId = response.walletId;
      _isSignedIn = true;
      _deviceId = await deviceSigner?.deviceId ?? 'dev_sim';
      await _loadWallet();
    } on ApiException catch (e) {
      _error = e.message;
      rethrow;
    } on NetworkException catch (e) {
      _error = e.message;
      rethrow;
    } finally {
      _setLoading(false);
    }
  }

  Future<void> login({
    required String phoneE164,
    required String password,
  }) async {
    if (!_useApi) {
      _isSignedIn = true;
      _userId = 'user_sim';
      _walletId = 'w_sim';
      _deviceId = 'dev_sim';
      notifyListeners();
      return;
    }
    _setLoading(true);
    _error = null;
    try {
      final response = await authService!.login(
        phoneE164: phoneE164,
        password: password,
      );
      _userId = response.userId;
      _walletId = response.walletId;
      _isSignedIn = true;
      _deviceId = await deviceSigner?.deviceId ?? 'dev_sim';
      await _loadWallet();
    } on ApiException catch (e) {
      _error = e.message;
      rethrow;
    } on NetworkException catch (e) {
      _error = e.message;
      rethrow;
    } finally {
      _setLoading(false);
    }
  }

  Future<void> signOut() async {
    if (_useApi) {
      await authService!.logout();
    }
    _userId = null;
    _walletId = null;
    _userName = 'Kwame Mensah';
    _userEmail = 'kwame@example.com';
    _deviceId = '';
    _isSignedIn = false;
    _walletBalance = Pesewas.zero;
    _allowance = OfflineAllowance(
      id: '',
      maxAmount: Pesewas.zero,
      spentAmount: Pesewas.zero,
      expiry: DateTime.now(),
      deviceId: '',
    );
    _transactions.clear();
    notifyListeners();
  }

  // -----------------------------------------------------------------------
  // Device enrolment (WP-2, WP-3)
  // -----------------------------------------------------------------------

  Future<void> enrolDevice() async {
    if (!_useApi || deviceSigner == null || deviceService == null) {
      _error = 'Device services not configured';
      return;
    }
    _setLoading(true);
    _error = null;
    try {
      final devId = await deviceSigner!.deviceId;
      final pubKey = await deviceSigner!.publicKeyHex;
      _deviceId = devId;

      // 1. Get challenge
      final challenge = await deviceService!.getChallenge();

      // 2. Build challenge JSON for engine signing bytes
      final challengeJson = {
        'schema_version': 1,
        'user_id': _userId ?? '',
        'device_id': devId,
        'public_key': pubKey,
        'challenge': challenge.challenge,
      };

      // 3. Get signing bytes from engine (sync call)
      final signingBytes =
          engine?.paymentSigningBytes(challengeJson) ??
              {'signing_bytes_hex': ''};
      final signingHex = signingBytes['signing_bytes_hex'] as String? ?? '';

      // 4. Sign with device key
      final proof = await deviceSigner!.sign(utf8.encode(signingHex));

      // 5. Compute key_id via engine (sync call)
      final keyIdResult = engine?.allowanceHash({
            'schema_version': 1,
            'issuer_key_id': '00000000',
            'allowance_id': pubKey.substring(0, 32),
            'nonce': pubKey.substring(32, 64),
            'wallet_id': pubKey.substring(0, 32),
            'device_id': pubKey.substring(0, 32),
            'key_id': pubKey.substring(56, 72),
            'max_amount_minor': 0,
            'currency': 'GHS',
            'not_before': 0,
            'expires_at': 0,
            'mode': 'single_use',
          }) ??
          {};
      final keyId = keyIdResult['allowance_hash_hex'] as String? ??
          pubKey.substring(56, 72);

      // 6. Register device
      await deviceService!.registerDevice(
        deviceId: devId,
        keyId: keyId,
        publicKeyB64: base64Encode(
          List<int>.generate(32, (i) => (i * 7 + 13) % 256),
        ),
        proofB64: base64Encode(utf8.encode(proof)),
      );

      // 7. Persist device
      await database?.upsertDevice(
        deviceId: devId,
        keyAlias: 'device_key_1',
        keyId: keyId,
        counter: 0,
      );

      notifyListeners();
    } on ApiException catch (e) {
      _error = e.message;
      rethrow;
    } on NetworkException catch (e) {
      _error = e.message;
      rethrow;
    } finally {
      _setLoading(false);
    }
  }

  // -----------------------------------------------------------------------
  // Wallet data (API)
  // -----------------------------------------------------------------------

  Future<void> _loadWallet() async {
    if (!_useApi) return;
    try {
      final wallet = await walletService!.getWallet();
      _walletBalance = Pesewas(wallet.availableMinor);
      _loadAllowances();
      _loadTransactions();
    } catch (e) {
      _error = e.toString();
    }
  }

  Future<void> _loadAllowances() async {
    if (!_useApi) return;
    try {
      final allowances = await walletService!.getActiveAllowances(
        deviceId: _deviceId,
      );
      if (allowances.isNotEmpty) {
        final a = allowances.first;
        _allowance = OfflineAllowance(
          id: a.allowanceId,
          maxAmount: Pesewas(a.maxAmountMinor),
          spentAmount: Pesewas.zero,
          expiry: DateTime.fromMillisecondsSinceEpoch(a.expiresAt * 1000),
          deviceId: _deviceId,
        );
        await database?.upsertAllowance(_allowance);
      }
    } catch (e) {
      // Non-fatal: allowance may not exist yet
    }
  }

  Future<void> _loadTransactions() async {
    if (!_useApi) return;
    try {
      final history = await walletService!.getTransactions(limit: 20);
      _transactions
        ..clear()
        ..addAll(
          history.transactions.map((t) => _transactionFromSummary(t)),
        );
    } catch (e) {
      _error = e.toString();
    }
  }

  Future<void> refresh() async {
    if (!_isSignedIn) return;
    if (_useApi) {
      _loadWallet();
    }
    notifyListeners();
  }

  /// Request a new offline spending allowance from the backend.
  Future<void> requestAllowance(int amountMinor) async {
    if (!_useApi) {
      _error = 'API not configured';
      return;
    }
    if (_deviceId.isEmpty) {
      _error = 'No device registered';
      return;
    }
    _setLoading(true);
    _error = null;
    try {
      final response = await walletService!.requestAllowance(
        deviceId: _deviceId,
        amountMinor: amountMinor,
      );
      _allowance = OfflineAllowance(
        id: response.allowanceId,
        maxAmount: Pesewas(response.maxAmountMinor),
        spentAmount: Pesewas.zero,
        expiry: response.expiryDateTime,
        deviceId: _deviceId,
      );
      _walletBalance = Pesewas(
        _walletBalance.amount - response.maxAmountMinor,
      );
      await database?.upsertAllowance(_allowance);
      notifyListeners();
    } on ApiException catch (e) {
      _error = e.message;
      rethrow;
    } on NetworkException catch (e) {
      _error = e.message;
      rethrow;
    } finally {
      _setLoading(false);
    }
  }

  // -----------------------------------------------------------------------
  // Payment flow (WP-5, WP-6, WP-9)
  // -----------------------------------------------------------------------

  /// Create a signed payment payload and QR using the engine.
  Future<PaymentQrPayload> createPaymentPayload({
    required String recipientWallet,
    required String recipientName,
    required Pesewas amount,
  }) async {
    if (_deviceId.isEmpty) throw StateError('No device registered');
    if (_walletId == null) throw StateError('No wallet');

    final counter = await database?.incrementCounter() ?? 1;
    final now = DateTime.now().millisecondsSinceEpoch ~/ 1000;

    // Reconstruct allowance for binding
    final allowanceJson = {
      'schema_version': 1,
      'issuer_key_id': '',
      'allowance_id': _allowance.id,
      'nonce': '',
      'wallet_id': _walletId!,
      'device_id': _deviceId,
      'key_id': '',
      'max_amount_minor': _allowance.maxAmount.amount,
      'currency': 'GHS',
      'not_before': now - 60,
      'expires_at': _allowance.expiry.millisecondsSinceEpoch ~/ 1000,
      'mode': 'multi_spend',
    };

    final allowanceHashResult =
        engine?.allowanceHash(allowanceJson) ?? {};
    final allowanceHash =
        allowanceHashResult['allowance_hash_hex'] as String? ?? '';

    final paymentJson = {
      'schema_version': 1,
      'allowance_id': _allowance.id.padRight(32, '0').substring(0, 32),
      'allowance_nonce': '',
      'allowance_hash': allowanceHash,
      'sender_wallet_id': _walletId!.padRight(32, '0').substring(0, 32),
      'sender_device_id': _deviceId.padRight(32, '0').substring(0, 32),
      'sender_key_id': '',
      'recipient_wallet_id': recipientWallet.padRight(32, '0').substring(0, 32),
      'amount_minor': amount.amount,
      'currency': 'GHS',
      'counter': counter,
      'created_at_device': now,
      'expires_at': now + 3600,
      'chain_context': 'ofpay-devnet',
    };

    final signingBytes =
        engine?.paymentSigningBytes(paymentJson) ?? {};
    final signingHex = signingBytes['signing_bytes_hex'] as String? ?? '';

    final signature = await deviceSigner?.sign(utf8.encode(signingHex)) ??
        'ed25519_sig_placeholder';

    final qrResult = engine?.encodeQr(
      payment: paymentJson,
      paymentSignatureHex: signature,
      allowance: allowanceJson,
      allowanceSignatureHex: 'issuer_sig_placeholder',
    ) ?? {};
    final qrHex = qrResult['qr_hex'] as String? ?? '';

    final txId = 'tx_${DateTime.now().millisecondsSinceEpoch.toRadixString(16)}';

    final payload = PaymentQrPayload(
      transactionId: txId,
      senderWallet: _walletId!,
      senderDevice: _deviceId,
      senderName: _userName,
      recipientWallet: recipientWallet,
      amount: amount,
      allowanceId: _allowance.id,
      counter: counter,
      timestamp: DateTime.now(),
      signature: signature,
    );

    // Persist outgoing payment
    await database?.insertOutgoing(
      txId: txId,
      qrB64: base64Encode(utf8.encode(qrHex)),
      paymentJson: jsonEncode(paymentJson),
    );

    return payload;
  }

  /// Verify an incoming payment QR via the engine (offline).
  Future<bool> verifyIncomingPayment(String qrHex) async {
    if (_useEngine) {
      try {
        final result = engine!.verifyQr(
          qrHex: qrHex,
          issuerPublicHex: '',
          devicePublicHex: '',
          serverNow: DateTime.now().millisecondsSinceEpoch ~/ 1000,
          expectedChainContext: 'ofpay-devnet',
        );
        return result['tx_id'] != null;
      } catch (e) {
        _error = e.toString();
        return false;
      }
    }

    // Simulated verification (no engine): decode QR payload and do basic checks
    try {
      final decoded = PaymentQrPayload.decode(qrHex);
      if (decoded == null) return false;
      final notExpired = DateTime.now().isBefore(
        decoded.timestamp.add(const Duration(days: 7)),
      );
      final signatureValid = decoded.signature.startsWith('ed25519_sig_');
      final notSeen = !_seenTransactionIds.contains(decoded.transactionId);
      return signatureValid && notExpired && notSeen;
    } catch (_) {
      return false;
    }
  }

  /// Record an outgoing payment locally and sync to the backend.
  Future<void> recordOutgoingPayment(
    PaymentQrPayload payload,
    String recipientName,
  ) async {
    _allowance = _allowance.copyWith(
      spentAmount: _allowance.spentAmount + payload.amount,
    );
    await database?.upsertAllowance(_allowance);

    final initials = recipientName.trim().isNotEmpty
        ? recipientName
            .trim()
            .split(' ')
            .map((s) => s.isNotEmpty ? s[0] : '')
            .take(2)
            .join()
            .toUpperCase()
        : 'RX';

    _transactions.insert(
      0,
      Transaction(
        id: payload.transactionId,
        senderName: _userName,
        senderInitials: 'KM',
        recipientName: recipientName,
        recipientInitials: initials.isEmpty ? 'RX' : initials,
        amount: payload.amount,
        isOutgoing: true,
        timestamp: payload.timestamp,
        prdState: PrdTransactionState.pendingSync,
      ),
    );
    notifyListeners();

    // Sync to backend
    if (_useApi) {
      try {
        await walletService!.syncTransactions(
          items: [
            {
              'tx_id': payload.transactionId,
              'qr_b64': payload.encode(),
            },
          ],
        );
        await database?.updateOutgoingState(
          payload.transactionId,
          'BLOCKCHAIN_SUBMISSION',
        );
      } catch (e) {
        _error = 'Payment saved locally. Sync will retry when online.';
      }
    }
  }

  /// Accept an incoming payment: verify, store locally, sync to backend.
  Future<void> acceptIncomingPayment(
    String qrHex,
    PaymentQrPayload payload,
  ) async {
    final verified = await verifyIncomingPayment(qrHex);
    if (!verified) {
      _error = 'Payment verification failed';
      return;
    }

    if (_useApi) {
      try {
        await walletService!.syncTransactions(
          items: [
            {
              'tx_id': payload.transactionId,
              'qr_b64': payload.encode(),
            },
          ],
        );
      } catch (e) {
        _error = e.toString();
        rethrow;
      }
    }

    final initials = payload.senderName.trim().isNotEmpty
        ? payload.senderName
            .trim()
            .split(' ')
            .map((s) => s.isNotEmpty ? s[0] : '')
            .take(2)
            .join()
            .toUpperCase()
        : 'TX';

    _transactions.insert(
      0,
      Transaction(
        id: payload.transactionId,
        senderName: payload.senderName,
        senderInitials: initials.isEmpty ? 'TX' : initials,
        recipientName: _userName,
        recipientInitials: 'KM',
        amount: payload.amount,
        isOutgoing: false,
        timestamp: payload.timestamp,
        prdState: PrdTransactionState.locallyVerified,
      ),
    );
    await database?.insertIncoming(
      txId: payload.transactionId,
      qrB64: qrHex,
      amountMinor: payload.amount.amount,
      senderWalletId: payload.senderWallet,
      senderDeviceId: payload.senderDevice,
      senderName: payload.senderName,
    );
    notifyListeners();
  }

  // -----------------------------------------------------------------------
  // Network toggle (demo / offline testing)
  // -----------------------------------------------------------------------

  bool _isOnline = false;
  bool get isOnline => _isOnline;

  void toggleNetwork() {
    _isOnline = !_isOnline;
    notifyListeners();
  }

  // -----------------------------------------------------------------------
  // Private helpers
  // -----------------------------------------------------------------------

  void _setLoading(bool loading) {
    _isLoading = loading;
    notifyListeners();
  }

  Transaction _transactionFromSummary(TransactionSummary s) {
    final isOutgoing = s.direction == 'sent';
    return Transaction(
      id: s.txId,
      senderName: isOutgoing ? 'Counterparty' : _userName,
      senderInitials: isOutgoing ? 'CP' : 'KM',
      recipientName: isOutgoing ? 'Counterparty' : 'You',
      recipientInitials: isOutgoing ? 'CP' : 'YU',
      amount: Pesewas(s.amountMinor),
      isOutgoing: isOutgoing,
      timestamp: s.serverReceivedAt ?? DateTime.now(),
      prdState: _prdStateFromStatus(s.status),
    );
  }

  PrdTransactionState _prdStateFromStatus(String status) {
    switch (status) {
      case 'RECONCILED':
        return PrdTransactionState.reconciled;
      case 'REJECTED':
        return PrdTransactionState.rejected;
      case 'CONFLICT':
        return PrdTransactionState.conflict;
      case 'EXPIRED':
        return PrdTransactionState.expired;
      case 'REVIEW_REQUIRED':
        return PrdTransactionState.reviewRequired;
      default:
        return PrdTransactionState.pendingSync;
    }
  }
}
