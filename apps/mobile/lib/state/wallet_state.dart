import 'package:flutter/material.dart';

import '../core/api_client.dart';
import '../core/currency.dart';
import '../models/allowance.dart';
import '../models/api_models.dart';
import '../models/qr_payload.dart';
import '../models/transaction.dart';
import '../services/auth_service.dart';
import '../services/device_service.dart';
import '../services/wallet_service.dart';

/// Application state: auth, wallet, allowances, transactions.
///
/// When [authService], [walletService] and [deviceService] are provided,
/// data is fetched from the OFPAY backend REST API (services/api).
/// When they are omitted (e.g. in unit tests), simulated local data is used.
class WalletState extends ChangeNotifier {
  final AuthService? authService;
  final WalletService? walletService;
  final DeviceService? deviceService;

  bool get _useApi => authService != null && walletService != null;

  // --- Identity -----------------------------------------------------------
  String? _userId;
  String? _walletId;
  String _userName = 'Kwame Mensah';
  String _userEmail = 'kwame@example.com';
  String _deviceId = 'kwame_98b2e04df1a2';

  String? get userId => _userId;
  String? get walletId => _walletId;
  String get userName => _userName;
  String get userEmail => _userEmail;
  String get deviceId => _deviceId;

  // --- Auth ---------------------------------------------------------------
  bool _isSignedIn = true; // default to signed-in for simulated mode
  bool _isLoading = false;
  String? _error;

  bool get isSignedIn => _isSignedIn;
  bool get isLoading => _isLoading;
  String? get error => _error;

  // --- Wallet balance -----------------------------------------------------
  Pesewas _walletBalance = const Pesewas(128050); // GH₵ 1,280.50

  Pesewas get walletBalance => _walletBalance;

  // --- Allowance ----------------------------------------------------------
  OfflineAllowance _allowance = OfflineAllowance(
    id: 'allw_410a88ef21c9',
    maxAmount: const Pesewas(50000), // GH₵ 500.00
    spentAmount: const Pesewas(18000), // GH₵ 180.00
    expiry: DateTime.now().add(const Duration(days: 6)),
    deviceId: 'kwame_98b2e04df1a2',
  );

  OfflineAllowance get allowance => _allowance;

  bool get isExpired => _allowance.isExpired;

  // --- Transactions -------------------------------------------------------
  final List<Transaction> _transactions = [
    Transaction(
      id: 'tx_91b2e04d0001',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Ama Asante',
      recipientInitials: 'AA',
      amount: const Pesewas(2500),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(minutes: 48)),
      prdState: PrdTransactionState.pendingSync,
    ),
    Transaction(
      id: 'tx_82c1f92a0002',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Kofi Owusu',
      recipientInitials: 'KO',
      amount: const Pesewas(6000),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(days: 1)),
      prdState: PrdTransactionState.reconciled,
    ),
    Transaction(
      id: 'tx_73d4a13b0003',
      senderName: 'Yaa Boateng',
      senderInitials: 'YB',
      recipientName: 'Kwame Mensah',
      recipientInitials: 'KM',
      amount: const Pesewas(4000),
      isOutgoing: false,
      timestamp: DateTime.now().subtract(const Duration(days: 3)),
      prdState: PrdTransactionState.reconciled,
    ),
    Transaction(
      id: 'tx_64e5b24c0004',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Esi Quaye',
      recipientInitials: 'EQ',
      amount: const Pesewas(1500),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(days: 4)),
      prdState: PrdTransactionState.rejected,
    ),
  ];

  List<Transaction> get transactions => List.unmodifiable(_transactions);

  WalletState({
    this.authService,
    this.walletService,
    this.deviceService,
  });

  // -----------------------------------------------------------------------
  // Auth
  // -----------------------------------------------------------------------

  /// Restore a previously saved session from secure storage.
  Future<bool> restoreSession() async {
    if (!_useApi) return _isSignedIn;
    return authService!.restoreSession();
  }

  /// Register a new user and simulated wallet.
  Future<void> register({
    required String phoneE164,
    required String password,
    String? displayName,
  }) async {
    if (!_useApi) {
      _isSignedIn = true;
      _userId = 'user_sim';
      _walletId = 'w_sim';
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
      _loadWallet();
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

  /// Log in an existing user.
  Future<void> login({
    required String phoneE164,
    required String password,
  }) async {
    if (!_useApi) {
      _isSignedIn = true;
      _userId = 'user_sim';
      _walletId = 'w_sim';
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
      _loadWallet();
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

  /// Log out and clear all local state.
  Future<void> signOut() async {
    if (_useApi) {
      await authService!.logout();
    }
    _userId = null;
    _walletId = null;
    _userName = 'Kwame Mensah';
    _userEmail = 'kwame@example.com';
    _deviceId = 'kwame_98b2e04df1a2';
    _isSignedIn = false;
    _walletBalance = const Pesewas(0);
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
  // Wallet data (API or simulated)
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

  /// Refresh wallet data from the API.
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
      // Simulated: just update local state
      _allowance = OfflineAllowance(
        id: 'allw_sim_${DateTime.now().millisecondsSinceEpoch}',
        maxAmount: Pesewas(amountMinor),
        spentAmount: Pesewas.zero,
        expiry: DateTime.now().add(const Duration(days: 7)),
        deviceId: _deviceId,
      );
      notifyListeners();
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
  // Payment flow (QR / sync)
  // -----------------------------------------------------------------------

  /// Create a payment payload for the recipient.
  PaymentQrPayload createPaymentPayload({
    required String recipientWallet,
    required String recipientName,
    required Pesewas amount,
  }) {
    final txId =
        'tx_${DateTime.now().millisecondsSinceEpoch.toRadixString(16)}';
    return PaymentQrPayload(
      transactionId: txId,
      senderWallet: _walletId ?? '',
      senderDevice: _deviceId,
      senderName: _userName,
      recipientWallet: recipientWallet,
      amount: amount,
      allowanceId: _allowance.id,
      counter: _transactions.length + 1,
      timestamp: DateTime.now(),
      signature: 'ed25519_sig_${txId}_${(_transactions.length + 1) * 31}',
    );
  }

  String get counterHash => (_transactions.length + 1 * 31).toRadixString(16);

  /// Record an outgoing payment locally and sync to the backend.
  Future<void> recordOutgoingPayment(
    PaymentQrPayload payload,
    String recipientName,
  ) async {
    _allowance = _allowance.copyWith(
      spentAmount: _allowance.spentAmount + payload.amount,
    );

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
    _seenTransactionIds.add(payload.transactionId);
    notifyListeners();

    // Sync to backend
    if (_useApi) {
      try {
        await walletService!.syncTransactions(
          items: [
            {
              'tx_id': payload.transactionId,
              'qr_b64': payload.encode(), // base64 of OFPAY1 bytes
            },
          ],
        );
      } catch (e) {
        // Sync may fail if offline; transaction stays pendingSync locally
        _error = 'Payment saved locally. Sync will retry when online.';
      }
    }
  }

  /// Verify an incoming payment QR via the backend (read-only preflight).
  /// Falls back to local engine verification when API is unavailable.
  Future<bool> verifyIncomingPayment(PaymentQrPayload payload) async {
    if (_useApi) {
      try {
        final result = await walletService!.verifyTransaction(
          txId: payload.transactionId,
          qrB64: payload.encode(),
        );
        return result.valid;
      } catch (e) {
        _error = e.toString();
        return false;
      }
    }

    // Local fallback verification (matches engine logic for tests)
    final signatureValid = payload.signature.startsWith('ed25519_sig_');
    final notExpired = DateTime.now().isBefore(
      payload.timestamp.add(const Duration(days: 7)),
    );
    final allowanceValid =
        payload.allowanceId.isNotEmpty && notExpired;
    final amountWithinAllowance =
        payload.amount.amount > 0 && payload.amount.amount <= 100000;
    final notSeen = !_seenTransactionIds.contains(payload.transactionId);

    return signatureValid &&
        allowanceValid &&
        amountWithinAllowance &&
        notSeen;
  }

  /// Accept an incoming payment: sync to backend and store locally.
  Future<void> acceptIncomingPayment(PaymentQrPayload payload) async {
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
    _seenTransactionIds.add(payload.transactionId);
    notifyListeners();
  }

  // -----------------------------------------------------------------------
  // Network toggle (kept for demo / offline testing)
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

  final Set<String> _seenTransactionIds = {
    'tx_91b2e04d0001',
    'tx_82c1f92a0002',
    'tx_73d4a13b0003',
    'tx_64e5b24c0004',
  };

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
