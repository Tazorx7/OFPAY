// lib/state/wallet_state.dart
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:uuid/uuid.dart';

import '../core/api_client.dart';
import '../core/currency.dart';
import '../core/encoding.dart';
import '../engine/pay_engine.dart';
import '../models/allowance.dart';
import '../models/api_models.dart';
import '../models/qr_payload.dart';
import '../models/sync_outcome.dart';
import '../models/transaction.dart';
import '../services/auth_service.dart';
import '../services/database.dart';
import '../services/device_signer.dart';
import '../services/device_service.dart';
import '../services/server_clock.dart';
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

  /// Explicit developer/demo mode. When false (the default), every path that
  /// would skip signatures or engine verification fails closed.
  final bool demoMode;

  /// Trusted server time, advanced monotonically between API responses.
  final ServerClock serverClock;

  bool get _useApi => authService != null && walletService != null;

  // --- Identity -----------------------------------------------------------
  String? _userId;
  String? _walletId;
  String _userName = 'Kwame Mensah';
  String _deviceId = '';
  bool _isDeviceEnrolled = false;

  String? get userId => _userId;
  String? get walletId => _walletId;
  String get userName => _userName;
  String get deviceId => _deviceId;

  /// Whether this device's public key has been registered with OFPAY.
  bool get isDeviceEnrolled => _isDeviceEnrolled;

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

  /// Unix seconds of the trusted current time for display checks. Falls back
  /// to the device clock only when no server anchor exists; payment flows
  /// refuse an unanchored clock.
  int get _displayNowSeconds {
    final now = serverClock.effectiveServerNow ?? DateTime.now();
    return now.millisecondsSinceEpoch ~/ 1000;
  }

  /// Whether the current allowance is expired according to the trusted
  /// [serverClock] (see [_displayNowSeconds] for the fallback).
  bool get isExpired => _allowance.isExpiredAt(_displayNowSeconds);

  /// Whether the current allowance's signed `not_before` is still in the
  /// future according to the trusted server clock.
  bool get isAllowanceNotYetValid =>
      _allowance.isNotYetValidAt(_displayNowSeconds);

  /// Whether an allowance has been issued to this device.
  bool get hasAllowance => _allowance.id.isNotEmpty;

  /// The real expiry of the current allowance, formatted for display.
  String get allowanceExpiryLabel => hasAllowance
      ? DateFormat('d MMM, HH:mm').format(_allowance.expiry.toLocal())
      : 'No active allowance';

  /// Returns why [amount] cannot be paid with the current allowance, or null
  /// when it can. Used by the UI and payment creation for the same rules.
  String? paymentErrorForAmount(Pesewas amount) {
    if (amount <= Pesewas.zero) {
      return 'Please enter an amount greater than zero.';
    }
    if (!_allowance.isSigned) {
      return demoMode ? null : 'No signed offline allowance is available.';
    }
    final now = serverClock.effectiveServerNow;
    if (now == null) {
      return 'Server time unavailable; connect to the network once.';
    }
    return _allowance.validateSpend(
      amountMinor: amount.amount,
      nowSeconds: now.millisecondsSinceEpoch ~/ 1000,
    );
  }

  // --- Server config (issuer keys + chain context) ------------------------
  static const String _metaChainContext = 'chain_context';
  static const String _metaIssuerKeys = 'issuer_keys';
  static const String _metaWalletBalance = 'wallet_balance_minor';
  static const String _metaPendingAllowanceKey = 'pending_allowance_key';
  static const String _metaPendingAllowanceFingerprint =
      'pending_allowance_fingerprint';

  List<IssuerKey> _issuerKeys = const [];
  String _chainContext = '';

  /// The issuer keys currently published by `GET /config/keys`.
  List<IssuerKey> get issuerKeys => List.unmodifiable(_issuerKeys);

  /// The chain context every signed payment must carry, as reported by the
  /// server. Empty until the first successful `/config/keys` fetch.
  String get chainContext => _chainContext;

  // --- Wallet card (OFPAYW1) ----------------------------------------------
  RecipientQrPayload? _walletCard;
  String? _walletCardError;

  /// The signed wallet card this device publishes, or null until it can be
  /// built (no engine / not enrolled / no wallet id).
  RecipientQrPayload? get walletCard => _walletCard;
  String? get walletCardError => _walletCardError;

  // --- Cached verification keys -------------------------------------------
  /// `key_id` (hex) -> device key metadata (public key, status, validity
  /// window), so a payment can be verified while offline and unusable keys are
  /// rejected instead of cached forever as raw bytes.
  final Map<String, DeviceKeyResponse> _deviceKeys = {};
  final Map<String, String> _issuerKeyHex = {};

  // --- Transactions -------------------------------------------------------
  final List<Transaction> _transactions = [];
  final Set<String> _seenTransactionIds = {};

  List<Transaction> get transactions => List.unmodifiable(_transactions);

  WalletState({
    this.authService,
    this.walletService,
    this.deviceService,
    this.deviceSigner,
    this.engine,
    this.database,
    this.demoMode = false,
    ServerClock? serverClock,
  }) : serverClock = serverClock ?? ServerClock(database: database);

  // -----------------------------------------------------------------------
  // Auth
  // -----------------------------------------------------------------------

  /// Records `meta.server_time` from an API response (A4).
  void recordServerTime(DateTime serverTime) => serverClock.record(serverTime);

  Future<bool> restoreSession() async {
    if (!_useApi) return false;
    await serverClock.load();
    final auth = authService!;
    final restored = await auth.restoreSession();
    if (!restored) return false;

    _userId = auth.storage.userId;
    _walletId = auth.storage.walletId;
    _isSignedIn = true;
    await _restoreLocalState();

    // Hydrate from the backend before the UI treats startup as complete, but
    // never block a returning user on a slow or missing network: the local
    // snapshot above is already usable offline.
    try {
      await refresh().timeout(const Duration(seconds: 3));
    } catch (_) {
      // Offline or slow network: keep the restored local snapshot.
    }
    notifyListeners();
    return true;
  }

  /// Loads the persisted local snapshot (device, config, allowance, balance)
  /// so a restored session works before (or without) the first network call.
  Future<void> _restoreLocalState() async {
    final signer = deviceSigner;
    if (signer != null && await signer.isEnrolled) {
      _deviceId = await signer.deviceId;
      _isDeviceEnrolled = true;
      final keyId = await signer.enrolledKeyId;
      final publicKeyHex = await signer.readPublicKeyHex();
      if (keyId != null && keyId.isNotEmpty && publicKeyHex != null) {
        _rememberLocalDeviceKey(keyId, publicKeyHex);
      }
    } else if (_deviceId.isEmpty) {
      final row = await database?.getDevice();
      final storedId = row?['device_id'] as String?;
      if (storedId != null && storedId.isNotEmpty) _deviceId = storedId;
    }
    await _restoreLocalConfig();
    await _restoreLocalAllowance();
    final balanceRaw = await database?.getMeta(_metaWalletBalance);
    if (balanceRaw != null) {
      final minor = int.tryParse(balanceRaw);
      if (minor != null && minor >= 0) _walletBalance = Pesewas(minor);
    }
  }

  Future<void> register({
    required String phoneE164,
    required String password,
    String? displayName,
  }) async {
    if (!_useApi) {
      if (!demoMode) {
        _error = 'API not configured';
        throw StateError('API not configured');
      }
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
      final chosenName = displayName?.trim();
      if (chosenName != null && chosenName.isNotEmpty) {
        _userName = chosenName;
      }
      _isDeviceEnrolled = false;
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
      if (!demoMode) {
        _error = 'API not configured';
        throw StateError('API not configured');
      }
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
      _isDeviceEnrolled = false;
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
    await deviceSigner?.delete();
    await database?.clearUserData();
    _userId = null;
    _walletId = null;
    _userName = 'Kwame Mensah';
    _deviceId = '';
    _isDeviceEnrolled = false;
    _isSignedIn = false;
    _error = null;
    _walletBalance = Pesewas.zero;
    _allowance = OfflineAllowance(
      id: '',
      maxAmount: Pesewas.zero,
      spentAmount: Pesewas.zero,
      expiry: DateTime.now(),
      deviceId: '',
    );
    _transactions.clear();
    _seenTransactionIds.clear();
    _issuerKeys = const [];
    _chainContext = '';
    _issuerKeyHex.clear();
    _deviceKeys.clear();
    _walletCard = null;
    _walletCardError = null;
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
    final engine = this.engine;
    if (engine == null) {
      _error = 'Payment engine unavailable';
      return;
    }
    _setLoading(true);
    _error = null;
    try {
      final userId = _userId;
      if (userId == null) throw StateError('Not signed in');

      final devId = await deviceSigner!.deviceId;
      _deviceId = devId;

      // The key pair stays in native/secure storage: Dart only ever sees the
      // 32-byte public key and signatures.
      final publicKeyHex = await deviceSigner!.publicKeyHex;
      final keyIdHex = engine.keyId(publicKeyHex);

      // 1. One-time challenge (standard base64 of a 32-byte nonce).
      final challenge = await deviceService!.getChallenge();

      // 2. The `ofpay/challenge/v1` bytes. Ids travel as raw 16 bytes, so a
      //    dashed UUID must be stripped before it reaches the engine.
      final challengeJson = <String, Object?>{
        'schema_version': 1,
        'user_id': uuidToHex16(userId),
        'device_id': uuidToHex16(devId),
        'public_key': publicKeyHex,
        'challenge': base64ToHex(challenge.challenge),
      };
      final signingHex = engine.challengeSigningBytesHex(challengeJson);

      // 3. Sign exactly those bytes — never the hex spelling of them.
      final proofHex = await deviceSigner!.sign(hexToBytes(signingHex));

      // 4. Register the key with its proof of possession.
      await deviceService!.registerDevice(
        deviceId: devId,
        keyId: keyIdHex,
        publicKeyB64: hexToBase64(publicKeyHex),
        proofB64: hexToBase64(proofHex),
      );

      // 5. Remember the key and persist the device row.
      await deviceSigner!.markEnrolled(keyIdHex);
      _isDeviceEnrolled = true;
      _rememberLocalDeviceKey(keyIdHex, publicKeyHex);
      await database?.upsertDevice(
        deviceId: devId,
        keyAlias: 'device_key_1',
        keyId: keyIdHex,
        counter: 0,
      );
      await _buildWalletCard();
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

  /// Builds (and signs) this device's `OFPAYW1` wallet card so peers can scan
  /// the wallet instead of typing an id.
  Future<void> _buildWalletCard() async {
    final engine = this.engine;
    final signer = deviceSigner;
    final walletId = _walletId;
    if (engine == null ||
        signer == null ||
        walletId == null ||
        _deviceId.isEmpty) {
      return;
    }
    try {
      final publicKeyHex = await signer.publicKeyHex;
      final keyIdHex = engine.keyId(publicKeyHex);
      final now = serverClock.effectiveServerNow;
      if (now == null) {
        _walletCardError =
            'Server time unavailable; connect to the network once';
        return;
      }
      final expiresAt =
          now.add(const Duration(days: 7)).millisecondsSinceEpoch ~/ 1000;
      final cardJson = <String, Object?>{
        'schema_version': 1,
        'wallet_id': uuidToHex16(walletId),
        'device_id': uuidToHex16(_deviceId),
        'key_id': keyIdHex,
        'expires_at': expiresAt,
      };
      final signingHex = engine.walletIdSigningBytesHex(cardJson);
      final signatureHex = await signer.sign(hexToBytes(signingHex));
      final qrHex = engine.encodeWalletIdQrHex(
        walletId: cardJson,
        signatureHex: signatureHex,
      );
      _walletCard = RecipientQrPayload(
        walletId: walletId,
        deviceId: _deviceId,
        recipientName: _userName,
        keyIdHex: keyIdHex,
        expiresAt: expiresAt,
        qrHex: qrHex,
      );
      _walletCardError = null;
      _rememberLocalDeviceKey(keyIdHex, publicKeyHex);
    } catch (e) {
      _walletCardError = e.toString();
    }
  }

  /// Decodes and verifies a scanned `OFPAYW1` wallet card.
  ///
  /// The recipient's device key is fetched from `GET /devices/keys/{key_id}`
  /// and cached, so scanning the same wallet offline later still works.
  /// Returns null when the card is malformed or its signature does not bind to
  /// the published device key.
  Future<RecipientQrPayload?> readWalletCard(String raw) async {
    final engine = this.engine;
    if (engine == null) {
      if (!demoMode) {
        _error = 'Payment engine unavailable';
        return null;
      }
      return RecipientQrPayload.decode(raw);
    }
    try {
      final now = serverClock.effectiveServerNow;
      if (now == null) {
        _error = 'Server time unavailable; connect to the network once';
        return null;
      }
      final fields = engine.decodeWalletIdQr(raw);
      final keyIdHex = fields['key_id_hex'] as String;
      final publicKeyHex = await _devicePublicKeyHex(keyIdHex);
      if (publicKeyHex == null) {
        _error ??= 'Unknown recipient device key';
        return null;
      }
      final now = serverClock.effectiveServerNow;
      if (now == null) {
        _error = 'Server time unavailable; connect to the network once';
        return null;
      }
      final verified = engine.verifyWalletIdQr(
        qrHex: raw,
        publicKeyHex: publicKeyHex,
        serverNow: now.millisecondsSinceEpoch ~/ 1000,
      );
      if (verified['valid'] != true) return null;
      final expiresAt = verified['expires_at'] as int;
      if (now.millisecondsSinceEpoch ~/ 1000 >= expiresAt) {
        _error = 'This wallet code has expired';
        return null;
      }
      final walletId = hex16ToUuid(verified['wallet_id_hex'] as String);
      return RecipientQrPayload.fromCard(
        walletIdHex: verified['wallet_id_hex'] as String,
        deviceIdHex: verified['device_id_hex'] as String,
        keyIdHex: verified['key_id_hex'] as String,
        expiresAt: expiresAt,
        qrHex: raw,
        // The signed card carries no display name; show a short wallet label.
        recipientName: 'Wallet ${_shortenId(walletId)}',
      );
    } on PayEngineException catch (e) {
      if (e.code == 'EXPIRED') {
        _error = 'This wallet code has expired';
      } else {
        _error = e.toString();
      }
      return null;
    } catch (e) {
      _error = e.toString();
      return null;
    }
  }

  /// Decodes scanned QR bytes (hex) into a payment preview.
  ///
  /// Signed `OFPAY1` payloads are decoded by the engine; the preview is not
  /// trusted until [verifyIncomingPayment] passes. The legacy unsigned
  /// `OFPAY_PAY:` string is accepted only in explicit demo mode without an
  /// engine; a production build fails closed.
  /// Returns null for anything that is not an OFPAY payment.
  Future<PaymentQrPayload?> readPaymentPayload(String qrHex) async {
    final engine = this.engine;
    if (engine != null) {
      try {
        final decoded = engine.decodeQr(qrHex);
        final senderWallet = hex16ToUuid(
          decoded['sender_wallet_id_hex'] as String,
        );
        return PaymentQrPayload(
          transactionId: decoded['tx_id'] as String,
          senderWallet: senderWallet,
          senderDevice: hex16ToUuid(decoded['sender_device_id_hex'] as String),
          senderName: _shortenId(senderWallet),
          recipientWallet: hex16ToUuid(
            decoded['recipient_wallet_id_hex'] as String,
          ),
          amount: Pesewas(decoded['amount_minor'] as int),
          allowanceId: hex16ToUuid(decoded['allowance_id_hex'] as String),
          counter: decoded['counter'] as int,
          timestamp: serverClock.effectiveServerNow ?? DateTime.now(),
          signature: decoded['payment_signature_hex'] as String,
          qrHex: qrHex,
        );
      } catch (_) {
        _error = 'That code is not a valid OFPAY payment code';
        return null;
      }
    }
    if (!demoMode) {
      _error = 'Payment engine unavailable';
      return null;
    }
    try {
      final text = qrHex.startsWith('OFPAY_PAY:')
          ? qrHex
          : utf8.decode(hexToBytes(qrHex));
      return PaymentQrPayload.decode(text);
    } catch (_) {
      return null;
    }
  }

  String _shortenId(String value) =>
      value.length <= 12 ? value : '${value.substring(0, 8)}…';

  // -----------------------------------------------------------------------
  // Wallet data (API)
  // -----------------------------------------------------------------------

  Future<void> _loadWallet() async {
    if (!_useApi) return;
    try {
      final wallet = await walletService!.getWallet();
      if (_walletId == null || _walletId!.isEmpty) {
        _walletId = wallet.walletId;
      }
      _walletBalance = Pesewas(wallet.availableMinor);
      await _persistMeta(_metaWalletBalance, '${wallet.availableMinor}');
      await _loadConfig();
      await _ensureDeviceReady();
      await _loadAllowances();
      await _loadTransactions();
    } catch (e) {
      _error = e.toString();
    }
  }

  Future<void> _persistMeta(String key, String value) async {
    try {
      await database?.setMeta(key, value);
    } catch (_) {
      // Local cache write failures must not break online operations.
    }
  }

  /// Fetches the issuer keys and chain context. Both are server-owned: the app
  /// must never hardcode `chain_context`.
  Future<void> _loadConfig() async {
    if (!_useApi) return;
    try {
      final config = await walletService!.getConfigKeys();
      _issuerKeys = config.keys;
      _chainContext = config.chainContext;
      _issuerKeyHex.clear();
      for (final key in config.keys) {
        _issuerKeyHex[key.keyId] = base64ToHex(key.publicKeyB64);
      }
      // Persist for offline verification after a relaunch.
      await _persistMeta(_metaChainContext, _chainContext);
      await _persistMeta(
        _metaIssuerKeys,
        jsonEncode(config.keys
            .map((k) => {
                  'key_id': k.keyId,
                  'public_key_b64': k.publicKeyB64,
                  'algorithm': k.algorithm,
                })
            .toList()),
      );
    } catch (_) {
      // Leave the cache empty; verification reports a clear error instead.
    }
  }

  /// Loads the persisted chain context and issuer keys for offline verification
  /// after a relaunch.
  Future<void> _restoreLocalConfig() async {
    final db = database;
    if (db == null) return;
    final storedContext = await db.getMeta(_metaChainContext);
    if (storedContext != null && storedContext.isNotEmpty) {
      _chainContext = storedContext;
    }
    final rawKeys = await db.getMeta(_metaIssuerKeys);
    if (rawKeys == null || rawKeys.isEmpty) return;
    try {
      final decoded = jsonDecode(rawKeys) as List<dynamic>;
      final keys = decoded
          .map((k) => IssuerKey.fromJson(k as Map<String, dynamic>))
          .toList();
      _issuerKeys = keys;
      for (final key in keys) {
        _issuerKeyHex[key.keyId] = base64ToHex(key.publicKeyB64);
      }
    } catch (_) {
      // Corrupt cache: fetched again on the next successful config call.
    }
  }

  /// Enrols the device the first time and keeps the wallet card fresh.
  Future<void> _ensureDeviceReady() async {
    if (!_useApi || deviceSigner == null || deviceService == null) return;
    try {
      _deviceId = await deviceSigner!.deviceId;
      if (await deviceSigner!.isEnrolled) {
        _isDeviceEnrolled = true;
        await _buildWalletCard();
      } else {
        await enrolDevice();
      }
    } catch (_) {
      // Enrolment failures surface through `_error`; the online app still works.
    }
  }

  /// `key_id` hex of this device's signing key (`''` without an engine).
  Future<String> _senderKeyIdHex() async {
    final engine = this.engine;
    final signer = deviceSigner;
    if (engine == null || signer == null) return '';
    return engine.keyId(await signer.publicKeyHex);
  }

  /// Caches this device's own key locally (no network metadata available).
  void _rememberLocalDeviceKey(String keyIdHex, String publicKeyHex) {
    _deviceKeys[keyIdHex] = DeviceKeyResponse(
      keyId: keyIdHex,
      deviceId: _deviceId,
      publicKeyB64: hexToBase64(publicKeyHex),
      status: 'active',
    );
  }

  /// True when [key] is usable at the trusted server time; sets `_error` when
  /// the clock is unavailable or the key is revoked/expired/not yet valid.
  bool _deviceKeyUsable(DeviceKeyResponse key, String keyIdHex) {
    final now = serverClock.effectiveServerNow;
    if (now == null) {
      _error = 'Server time unavailable; connect to the network once';
      return false;
    }
    if (!key.isUsableAt(now)) {
      _error = 'Device key $keyIdHex is revoked, expired, or not yet valid';
      return false;
    }
    return true;
  }

  /// 32-byte public key (hex) for [keyIdHex], from cache or `/devices/keys`.
  Future<String?> _devicePublicKeyHex(String keyIdHex) async {
    final cached = _deviceKeys[keyIdHex];
    if (cached != null) {
      if (!_deviceKeyUsable(cached, keyIdHex)) return null;
      return base64ToHex(cached.publicKeyB64);
    }
    if (deviceService == null) return null;
    try {
      final key = await deviceService!.getDeviceKey(keyIdHex);
      if (!_deviceKeyUsable(key, keyIdHex)) return null;
      _deviceKeys[keyIdHex] = key;
      return base64ToHex(key.publicKeyB64);
    } on ApiException catch (e) {
      _error = e.message;
      return null;
    } on NetworkException catch (e) {
      _error = e.message;
      return null;
    }
  }

  /// 32-byte issuer key (hex) for [keyIdHex], from cache or `/config/keys`.
  Future<String?> _issuerPublicKeyHex(String keyIdHex) async {
    final cached = _issuerKeyHex[keyIdHex];
    if (cached != null) return cached;
    await _loadConfig();
    return _issuerKeyHex[keyIdHex];
  }

  Future<void> _loadAllowances() async {
    if (!_useApi) return;
    try {
      final allowances = await walletService!.getActiveAllowances(
        deviceId: _deviceId,
      );
      if (allowances.isEmpty) {
        await _restoreLocalAllowance();
        return;
      }

      // Keep the allowance already in use when the server still lists it,
      // otherwise take the newest active one.
      var selected = allowances.first;
      for (final candidate in allowances) {
        if (candidate.allowanceId == _allowance.id) {
          selected = candidate;
          break;
        }
      }

      // Never lose spend recorded locally but not yet reflected by the
      // server (in-flight or failed syncs). The larger of the server's
      // consumed total and local spend wins for the same allowance id.
      var localSpent = 0;
      if (_allowance.id == selected.allowanceId) {
        localSpent = _allowance.spentAmount.amount;
      }
      final stored = await database?.getAllowances();
      if (stored != null) {
        for (final row in stored) {
          if (row.id == selected.allowanceId &&
              row.spentAmount.amount > localSpent) {
            localSpent = row.spentAmount.amount;
          }
        }
      }
      final consumed = selected.consumedMinor > localSpent
          ? selected.consumedMinor
          : localSpent;

      _allowance = OfflineAllowance(
        id: selected.allowanceId,
        maxAmount: Pesewas(selected.maxAmountMinor),
        spentAmount: Pesewas(consumed),
        expiry: selected.expiryDateTime,
        deviceId: _deviceId,
        nonceB64: selected.nonce,
        signatureB64: selected.signatureB64,
        issuerKeyId: selected.issuerKeyId,
        notBefore: selected.notBefore,
        mode: selected.mode,
      );
      await database?.upsertAllowance(_allowance);
    } catch (e) {
      // Offline or endpoint failure: keep/hydrate what was persisted locally,
      // including the signed fields needed to spend offline.
      await _restoreLocalAllowance();
    }
  }

  /// Hydrates the current allowance from SQLite without discarding a fresher
  /// in-memory allowance or any spend that only exists in memory.
  Future<void> _restoreLocalAllowance() async {
    final db = database;
    if (db == null) return;
    final stored = await db.getAllowances();
    if (stored.isEmpty) return;

    if (_allowance.isSigned) {
      OfflineAllowance? match;
      for (final row in stored) {
        if (row.id == _allowance.id) {
          match = row;
          break;
        }
      }
      final localSpent = match?.spentAmount.amount ?? 0;
      if (localSpent > _allowance.spentAmount.amount) {
        _allowance = _allowance.copyWith(spentAmount: Pesewas(localSpent));
      }
      return;
    }
    _allowance = stored.first;
  }

  Future<void> _loadTransactions() async {
    if (!_useApi) return;
    try {
      final history = await walletService!.getTransactions(limit: 20);
      _transactions
        ..clear()
        ..addAll(history.transactions.map((t) => _transactionFromSummary(t)));
    } catch (e) {
      _error = e.toString();
    }
  }

  Future<void> refresh() async {
    if (!_isSignedIn) return;
    if (_useApi) {
      await _loadWallet();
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
      final idempotencyKey = await _allowanceIdempotencyKey(amountMinor);
      final response = await walletService!.requestAllowance(
        deviceId: _deviceId,
        amountMinor: amountMinor,
        idempotencyKey: idempotencyKey,
      );
      _allowance = OfflineAllowance(
        id: response.allowanceId,
        maxAmount: Pesewas(response.maxAmountMinor),
        spentAmount: Pesewas(response.consumedMinor),
        expiry: response.expiryDateTime,
        deviceId: _deviceId,
        nonceB64: response.nonce,
        signatureB64: response.signatureB64,
        issuerKeyId: response.issuerKeyId,
        notBefore: response.notBefore,
        mode: response.mode,
      );
      _walletBalance = Pesewas(_walletBalance.amount - response.maxAmountMinor);
      await database?.upsertAllowance(_allowance);
      await _persistMeta(_metaWalletBalance, '${_walletBalance.amount}');
      await _clearAllowanceIdempotencyKey();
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

  /// Create a signed payment QR with the engine.
  ///
  /// Every input comes from either the issuer-signed allowance (nonce, ids,
  /// bounds) or the server (`chain_context`); the signature is produced by the
  /// device signer over the engine's signing bytes. Dart never builds canonical
  /// CBOR and never hashes.
  Future<PaymentQrPayload> createPaymentPayload({
    required String recipientWallet,
    required String recipientName,
    required Pesewas amount,
  }) async {
    if (_deviceId.isEmpty) throw StateError('No device registered');
    final walletId = _walletId;
    if (walletId == null) throw StateError('No wallet');

    final engine = this.engine;
    final signer = deviceSigner;
    if (engine == null || signer == null || !_allowance.isSigned) {
      if (!demoMode) {
        throw StateError(
          _allowance.isSigned
              ? 'Payment engine unavailable; cannot sign this payment'
              : 'No signed offline allowance; request one while online',
        );
      }
      return _createUnsignedPayload(
        recipientWallet: recipientWallet,
        amount: amount,
      );
    }

    final String recipientHex;
    try {
      recipientHex = uuidToHex16(recipientWallet);
    } on FormatException {
      throw StateError('Recipient wallet id is not a valid OFPAY wallet');
    }

    if (_chainContext.isEmpty) await _loadConfig();
    if (_chainContext.isEmpty) {
      throw StateError(
        'Chain context unavailable; connect to the network once',
      );
    }

    final serverNow = serverClock.effectiveServerNow;
    if (serverNow == null) {
      throw StateError('Server time unavailable; connect to the network once');
    }
    final now = serverNow.millisecondsSinceEpoch ~/ 1000;

    // Local enforcement mirrors the engine/backend: signed allowance required,
    // not_before reached, unexpired, single-use at most once, amount within
    // the remaining cap. Evaluated with the trusted server clock.
    final spendError = _allowance.validateSpend(
      amountMinor: amount.amount,
      nowSeconds: now,
    );
    if (spendError != null) throw StateError(spendError);

    final counter = await database?.incrementCounter() ?? 1;
    final senderKeyId = await _senderKeyIdHex();

    // The allowance exactly as the issuer signed it.
    final allowanceJson = _allowance.toEngineJson(
      walletIdHex: uuidToHex16(walletId),
      deviceIdHex: uuidToHex16(_deviceId),
      keyIdHex: senderKeyId,
    );
    final allowanceHash = engine.allowanceHashHex(allowanceJson);

    final paymentJson = <String, Object?>{
      'schema_version': 1,
      'allowance_id': uuidToHex16(_allowance.id),
      'allowance_nonce': base64ToHex(_allowance.nonceB64),
      'allowance_hash': allowanceHash,
      'sender_wallet_id': uuidToHex16(walletId),
      'sender_device_id': uuidToHex16(_deviceId),
      'sender_key_id': senderKeyId,
      'recipient_wallet_id': recipientHex,
      'amount_minor': amount.amount,
      'currency': 'GHS',
      'counter': counter,
      'created_at_device': now,
      'expires_at': _allowance.paymentExpiresAt(now),
      'chain_context': _chainContext,
    };

    final signingHex = engine.paymentSigningBytesHex(paymentJson);
    final signatureHex = await signer.sign(hexToBytes(signingHex));
    final qrHex = engine.encodeQrHex(
      payment: paymentJson,
      paymentSignatureHex: signatureHex,
      allowance: allowanceJson,
      allowanceSignatureHex: base64ToHex(_allowance.signatureB64),
    );
    final txId = engine.txIdHex(paymentJson);

    final payload = PaymentQrPayload(
      transactionId: txId,
      senderWallet: walletId,
      senderDevice: _deviceId,
      senderName: _userName,
      recipientWallet: recipientWallet,
      amount: amount,
      allowanceId: _allowance.id,
      counter: counter,
      timestamp: DateTime.fromMillisecondsSinceEpoch(now * 1000),
      signature: signatureHex,
      qrHex: qrHex,
    );

    // Persist the outgoing payment before it can be shown or synced. The
    // stable batch id doubles as the Idempotency-Key for every retry.
    await database?.insertOutgoing(
      txId: txId,
      qrB64: _qrB64(payload),
      paymentJson: jsonEncode(paymentJson),
      batchId: const Uuid().v4(),
      amountMinor: amount.amount,
      allowanceId: _allowance.id,
    );

    return payload;
  }

  /// Demo fallback when there is no engine or no signed allowance yet.
  Future<PaymentQrPayload> _createUnsignedPayload({
    required String recipientWallet,
    required Pesewas amount,
  }) async {
    if (!demoMode) {
      throw StateError('Unsigned payments are disabled');
    }
    final counter = await database?.incrementCounter() ?? 1;
    final now = serverClock.effectiveServerNow ?? DateTime.now();
    return PaymentQrPayload(
      transactionId: 'tx_${now.millisecondsSinceEpoch.toRadixString(16)}',
      senderWallet: _walletId ?? '',
      senderDevice: _deviceId,
      senderName: _userName,
      recipientWallet: recipientWallet,
      amount: amount,
      allowanceId: _allowance.id,
      counter: counter,
      timestamp: now,
      signature: '',
    );
  }

  /// Base64 of raw QR content: hex bytes for a signed QR, UTF-8 for the
  /// legacy demo string.
  String _qrB64Raw(String raw) =>
      raw.startsWith('OFPAY_PAY:') || raw.startsWith('OFPAY_RECV:')
          ? base64Encode(utf8.encode(raw))
          : base64Encode(hexToBytes(raw));

  /// Base64 of the QR bytes, as `POST /transactions/sync` expects.
  String _qrB64(PaymentQrPayload payload) => payload.qrHex.isNotEmpty
      ? base64Encode(hexToBytes(payload.qrHex))
      : base64Encode(utf8.encode(payload.encode()));

  /// Verify an incoming payment QR offline with the engine.
  ///
  /// The issuer key is selected from the cached `/config/keys` set by the
  /// `key_id` inside the signed allowance, and the sender key is fetched once
  /// from `/devices/keys/{key_id}` and cached, so repeat payments verify with
  /// no network.
  Future<bool> verifyIncomingPayment(String qrHex) async {
    final engine = this.engine;
    if (engine != null) {
      try {
        final preview = engine.decodeQr(qrHex);
        final issuerKeyId = preview['issuer_key_id_hex'] as String;
        final senderKeyId = preview['sender_key_id_hex'] as String;
        final txId = preview['tx_id'] as String;
        final recipientHex = preview['recipient_wallet_id_hex'] as String?;

        if (!await _isRecipientOf(recipientHex)) {
          _error = 'This payment is addressed to a different wallet';
          return false;
        }
        if (await _hasSeenTransaction(txId)) {
          _error = 'This payment has already been accepted';
          return false;
        }

        if (_chainContext.isEmpty) await _loadConfig();
        if (_chainContext.isEmpty) {
          _error = 'Chain context unavailable; connect to the network once';
          return false;
        }

        final issuerHex = await _issuerPublicKeyHex(issuerKeyId);
        if (issuerHex == null) {
          _error ??= 'Unknown issuer key $issuerKeyId';
          return false;
        }
        final deviceHex = await _devicePublicKeyHex(senderKeyId);
        if (deviceHex == null) {
          _error ??= 'Unknown sender device key $senderKeyId';
          return false;
        }

        // Refuse offline verification when the server-time offset is unknown
        // or stale; the device clock alone would let an expired QR pass (A4).
        final serverNow = serverClock.effectiveServerNow;
        if (serverNow == null) {
          _error = 'Server time unavailable; connect to the network once';
          return false;
        }

        final result = engine.verifyQr(
          qrHex: qrHex,
          issuerPublicHex: issuerHex,
          devicePublicHex: deviceHex,
          serverNow: serverNow.millisecondsSinceEpoch ~/ 1000,
          expectedChainContext: _chainContext,
        );
        if (result['tx_id'] == null) return false;
        if (result['recipient_wallet_id_hex'] !=
            preview['recipient_wallet_id_hex']) {
          _error = 'This payment is addressed to a different wallet';
          return false;
        }
        return true;
      } catch (e) {
        _error = e.toString();
        return false;
      }
    }

    // Simulated verification (no engine): only available in explicit demo
    // mode; a production build without the engine must fail closed.
    if (!demoMode) {
      _error = 'Payment engine unavailable';
      return false;
    }
    try {
      final decoded = PaymentQrPayload.decode(qrHex);
      if (decoded == null) return false;
      if (!_isRecipientAddress(decoded.recipientWallet)) {
        _error = 'This payment is addressed to a different wallet';
        return false;
      }
      if (await _hasSeenTransaction(decoded.transactionId)) {
        _error = 'This payment has already been accepted';
        return false;
      }
      final now = serverClock.effectiveServerNow ?? DateTime.now();
      final notExpired = now.isBefore(
        decoded.timestamp.add(const Duration(days: 7)),
      );
      final signatureValid = decoded.signature.startsWith('ed25519_sig_');
      return signatureValid && notExpired;
    } catch (_) {
      return false;
    }
  }

  /// Checks a 16-byte hex recipient wallet id against the signed-in wallet.
  Future<bool> _isRecipientOf(String? walletHex) async {
    final walletId = _walletId;
    if (walletId == null || walletId.isEmpty || walletHex == null) {
      return false;
    }
    try {
      return uuidToHex16(walletId) == walletHex.toLowerCase();
    } on FormatException {
      return false;
    }
  }

  /// Checks the legacy string form's recipient wallet against the signed-in
  /// wallet. Only used by the no-engine demo path.
  bool _isRecipientAddress(String recipient) {
    final walletId = _walletId;
    if (walletId == null || walletId.isEmpty) return false;
    return recipient.trim() == walletId;
  }

  /// True when [txId] was already accepted on this device (memory or SQLite).
  Future<bool> _hasSeenTransaction(String txId) async {
    if (_seenTransactionIds.contains(txId)) return true;
    if (_transactions.any((t) => t.id == txId && !t.isOutgoing)) return true;
    final db = database;
    if (db != null && await db.hasIncoming(txId)) return true;
    return false;
  }

  /// Record an outgoing payment locally and sync to the backend.
  Future<void> recordOutgoingPayment(
    PaymentQrPayload payload,
    String recipientName,
  ) async {
    // Defensive re-check before charging local spend: the allowance cap,
    // expiry, `not_before` and single-use rules must hold at record time too.
    if (_allowance.isSigned) {
      final serverNow = serverClock.effectiveServerNow;
      if (serverNow == null) {
        throw StateError(
          'Server time unavailable; connect to the network once',
        );
      }
      final spendError = _allowance.validateSpend(
        amountMinor: payload.amount.amount,
        nowSeconds: serverNow.millisecondsSinceEpoch ~/ 1000,
      );
      if (spendError != null) throw StateError(spendError);
    }
    // Guarantee a durable outbox row even when the caller did not come from
    // `createPaymentPayload` (e.g. tests or legacy payloads).
    final db = database;
    if (db != null) {
      final existing = await db.getOutgoing(payload.transactionId);
      if (existing == null) {
        await db.insertOutgoing(
          txId: payload.transactionId,
          qrB64: _qrB64(payload),
          paymentJson: jsonEncode({
            'tx_id': payload.transactionId,
            'allowance_id': payload.allowanceId.isNotEmpty
                ? payload.allowanceId
                : _allowance.id,
            'amount_minor': payload.amount.amount,
            'counter': payload.counter,
          }),
          batchId: const Uuid().v4(),
          amountMinor: payload.amount.amount,
          allowanceId: payload.allowanceId.isNotEmpty
              ? payload.allowanceId
              : _allowance.id,
        );
      }
    }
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

    // Sync to backend. Only the per-item results say whether the payment was
    // accepted, needs review, or was rejected; HTTP 200 alone means nothing.
    if (_useApi) {
      try {
        final txId = payload.transactionId;
        final row = await database?.getOutgoing(txId);
        var batchId = (row?['batch_id'] as String?) ?? '';
        if (batchId.isEmpty) {
          batchId = const Uuid().v4();
          await database?.updateOutgoingBatchId(txId, batchId);
        }
        final response = await walletService!.syncTransactions(
          items: [
            {'tx_id': txId, 'qr_b64': _qrB64(payload)},
          ],
          batchId: batchId,
        );
        final outcome = interpretSyncResponse(response, txId);
        if (outcome.transient) {
          final nowMs = DateTime.now().millisecondsSinceEpoch;
          await database?.markOutgoingAttempt(
            txId,
            error: outcome.error ?? 'TRANSIENT',
            nextAttemptAtMs: nowMs + retryDelayMs(0),
          );
          _error = 'Payment saved locally. Sync will retry when online.';
          notifyListeners();
        } else {
          await applyOutgoingOutcome(txId, outcome.state);
        }
      } catch (e) {
        _error = 'Payment saved locally. Sync will retry when online.';
      }
    }
  }

  /// Applies a definitive server sync/chain outcome to a persisted outgoing
  /// payment.
  ///
  /// Honors the exact server state instead of assuming success. Terminal
  /// failures refund the locally reserved allowance spend once, guarded by the
  /// atomic row transition so retries cannot double-refund.
  Future<bool> applyOutgoingOutcome(String txId, String state) async {
    final normalized = normalizeServerTransactionState(state) ?? state;
    final db = database;
    var changed = false;
    if (db != null) {
      try {
        final previous = await db.transitionOutgoingState(
          txId,
          normalized,
          refundSpend: isTerminalFailureState(normalized),
        );
        if (previous != null) {
          changed = true;
          if (isTerminalFailureState(normalized) &&
              !isTerminalFailureState(previous)) {
            await _reloadCurrentAllowanceSpend();
          }
        }
      } catch (_) {
        // Local persistence failed; still show the honest server state.
      }
    }
    _updateTransactionState(txId, prdStateFromStatus(normalized));
    notifyListeners();
    return changed;
  }

  /// Applies a server chain outcome to a locally accepted incoming payment.
  Future<bool> applyIncomingOutcome(String txId, String state) async {
    final normalized = normalizeServerTransactionState(state) ?? state;
    final db = database;
    var changed = false;
    if (db != null) {
      try {
        final previous = await db.transitionIncomingState(txId, normalized);
        changed = previous != null;
      } catch (_) {
        // Local persistence failed; still show the honest server state.
      }
    }
    _updateTransactionState(txId, prdStateFromStatus(normalized));
    notifyListeners();
    return changed;
  }

  /// Accept an incoming payment: verify, store locally as `LOCALLY_VERIFIED`.
  ///
  /// Only the sender's own device may upload a payment to `POST
  /// /transactions/sync`; the recipient records the locally verified QR and
  /// sees settlement when the sender syncs and the chain confirms.
  Future<bool> acceptIncomingPayment(
    String qrHex,
    PaymentQrPayload payload,
  ) async {
    final verified = await verifyIncomingPayment(qrHex);
    if (!verified) {
      _error ??= 'Payment verification failed';
      return false;
    }

    final db = database;
    if (db != null) {
      final inserted = await db.insertIncoming(
        txId: payload.transactionId,
        qrB64: _qrB64Raw(qrHex),
        amountMinor: payload.amount.amount,
        senderWalletId: payload.senderWallet,
        senderDeviceId: payload.senderDevice,
        senderName: payload.senderName,
      );
      if (!inserted) {
        _seenTransactionIds.add(payload.transactionId);
        _error = 'This payment has already been accepted';
        return false;
      }
    }
    _seenTransactionIds.add(payload.transactionId);
    _error = null;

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
    notifyListeners();
    return true;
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
      prdState: prdStateFromStatus(s.status),
    );
  }

  void _updateTransactionState(String txId, PrdTransactionState state) {
    final index = _transactions.indexWhere((t) => t.id == txId);
    if (index == -1) return;
    final current = _transactions[index];
    if (current.prdState == state) return;
    _transactions[index] = current.copyWith(prdState: state);
  }

  Future<void> _reloadCurrentAllowanceSpend() async {
    final db = database;
    if (db == null) return;
    final rows = await db.getAllowances();
    for (final row in rows) {
      if (row.id == _allowance.id) {
        _allowance = _allowance.copyWith(spentAmount: row.spentAmount);
        return;
      }
    }
  }

  Future<String> _allowanceIdempotencyKey(int amountMinor) async {
    final db = database;
    final fingerprint = '$_deviceId:$amountMinor';
    if (db != null) {
      final storedKey = await db.getMeta(_metaPendingAllowanceKey);
      const fingerprintKey = _metaPendingAllowanceFingerprint;
      final storedFingerprint = await db.getMeta(fingerprintKey);
      if (storedKey != null &&
          storedKey.isNotEmpty &&
          storedFingerprint == fingerprint) {
        return storedKey;
      }
      final key = const Uuid().v4();
      await _persistMeta(_metaPendingAllowanceKey, key);
      await _persistMeta(_metaPendingAllowanceFingerprint, fingerprint);
      return key;
    }
    return const Uuid().v4();
  }

  Future<void> _clearAllowanceIdempotencyKey() async {
    await database?.deleteMeta(_metaPendingAllowanceKey);
    await database?.deleteMeta(_metaPendingAllowanceFingerprint);
  }

  // -----------------------------------------------------------------------
  // Test seams (E7)
  // -----------------------------------------------------------------------

  /// Test-only: simulate a signed-in session in demo mode.
  @visibleForTesting
  void forceSignedInForTest(String userId, String walletId, String deviceId) {
    _userId = userId;
    _walletId = walletId;
    _deviceId = deviceId;
    _isSignedIn = true;
  }

  /// Test-only: replace the in-memory transaction list.
  @visibleForTesting
  void setTransactionsForTest(List<Transaction> transactions) {
    _transactions
      ..clear()
      ..addAll(transactions);
  }
}
