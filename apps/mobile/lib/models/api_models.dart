import 'package:intl/intl.dart';

/// ============================================================================
/// Request models
/// ============================================================================

class RegisterRequest {
  final String phoneE164;
  final String password;
  final String? displayName;

  RegisterRequest({
    required this.phoneE164,
    required this.password,
    this.displayName,
  });

  Map<String, dynamic> toJson() {
    return {
      'phone_e164': phoneE164,
      'password': password,
      if (displayName != null) 'display_name': displayName,
    };
  }
}

class LoginRequest {
  final String phoneE164;
  final String password;

  LoginRequest({required this.phoneE164, required this.password});

  Map<String, dynamic> toJson() {
    return {'phone_e164': phoneE164, 'password': password};
  }
}

class DeviceRegisterRequest {
  final String deviceId;
  final String keyId;
  final String publicKeyB64;
  final String proofB64;

  DeviceRegisterRequest({
    required this.deviceId,
    required this.keyId,
    required this.publicKeyB64,
    required this.proofB64,
  });

  Map<String, dynamic> toJson() {
    return {
      'device_id': deviceId,
      'key_id': keyId,
      'algorithm': 'Ed25519',
      'public_key_b64': publicKeyB64,
      'proof_b64': proofB64,
    };
  }
}

class AllowanceRequest {
  final String deviceId;
  final int amountMinor;

  AllowanceRequest({required this.deviceId, required this.amountMinor});

  Map<String, dynamic> toJson() {
    return {'device_id': deviceId, 'amount_minor': amountMinor};
  }
}

class TransactionSyncItem {
  final String txId;
  final String qrB64;

  TransactionSyncItem({required this.txId, required this.qrB64});

  Map<String, dynamic> toJson() {
    return {'tx_id': txId, 'qr_b64': qrB64};
  }
}

class TransactionSyncRequest {
  final String batchId;
  final List<TransactionSyncItem> items;

  TransactionSyncRequest({required this.batchId, required this.items});

  Map<String, dynamic> toJson() {
    return {
      'batch_id': batchId,
      'items': items.map((i) => i.toJson()).toList(),
    };
  }
}

class TransactionVerifyRequest {
  final String txId;
  final String qrB64;

  TransactionVerifyRequest({required this.txId, required this.qrB64});

  Map<String, dynamic> toJson() {
    return {'tx_id': txId, 'qr_b64': qrB64};
  }
}

/// ============================================================================
/// Response models
/// ============================================================================

class AuthResponse {
  final String userId;
  final String walletId;
  final String token;
  final DateTime expiresAt;

  AuthResponse({
    required this.userId,
    required this.walletId,
    required this.token,
    required this.expiresAt,
  });

  factory AuthResponse.fromJson(Map<String, dynamic> json) {
    return AuthResponse(
      userId: json['user_id'] as String,
      walletId: json['wallet_id'] as String,
      token: json['token'] as String,
      expiresAt: DateTime.parse(json['expires_at'] as String),
    );
  }
}

class WalletResponse {
  final String walletId;
  final int availableMinor;
  final int reservedMinor;
  final int version;

  WalletResponse({
    required this.walletId,
    required this.availableMinor,
    required this.reservedMinor,
    required this.version,
  });

  factory WalletResponse.fromJson(Map<String, dynamic> json) {
    return WalletResponse(
      walletId: json['wallet_id'] as String,
      availableMinor: json['available_minor'] as int,
      reservedMinor: json['reserved_minor'] as int,
      version: json['version'] as int,
    );
  }

  /// Formats available balance as "GH₵ 1,280.50"
  String availableFormatted() {
    return PesewasDisplay.format(availableMinor);
  }

  /// Formats reserved balance as "GH₵ 500.00"
  String reservedFormatted() {
    return PesewasDisplay.format(reservedMinor);
  }
}

class AllowanceResponse {
  final String allowanceId;
  final String nonce;
  final int maxAmountMinor;

  /// Server-side consumed total in pesewas (0 on a fresh allowance).
  final int consumedMinor;
  final String mode;
  final int notBefore;
  final int expiresAt;
  final String signatureB64;
  final String issuerKeyId;

  AllowanceResponse({
    required this.allowanceId,
    required this.nonce,
    required this.maxAmountMinor,
    this.consumedMinor = 0,
    required this.mode,
    required this.notBefore,
    required this.expiresAt,
    required this.signatureB64,
    required this.issuerKeyId,
  });

  factory AllowanceResponse.fromJson(Map<String, dynamic> json) {
    return AllowanceResponse(
      allowanceId: json['allowance_id'] as String,
      nonce: json['nonce'] as String,
      maxAmountMinor: json['max_amount_minor'] as int,
      consumedMinor: json['consumed_minor'] as int? ?? 0,
      mode: json['mode'] as String,
      notBefore: json['not_before'] as int,
      expiresAt: json['expires_at'] as int,
      signatureB64: json['signature_b64'] as String,
      issuerKeyId: json['issuer_key_id'] as String,
    );
  }

  DateTime get expiryDateTime =>
      DateTime.fromMillisecondsSinceEpoch(expiresAt * 1000);

  bool get isExpired => DateTime.now().isAfter(expiryDateTime);

  int get availableMinor {
    final remaining = maxAmountMinor - consumedMinor;
    return remaining > 0 ? remaining : 0;
  }
}

/// A live offline allowance as returned by `POST /allowances` and
/// `GET /allowances/active` (both use the same shape).
///
/// The bytes here are exactly what the issuer signed: they must be kept
/// verbatim so `ofpay_allowance_hash` over the same fields reproduces the
/// `allowance_hash` the server will recompute.
class ActiveAllowance {
  final String allowanceId;

  /// Standard base64 of the 32-byte nonce.
  final String nonce;
  final int maxAmountMinor;
  final int consumedMinor;
  final String mode;
  final int notBefore;
  final int expiresAt;

  /// Standard base64 of the issuer signature over the allowance bytes.
  final String signatureB64;

  /// Lower-case hex of the issuer's 8-byte `key_id`.
  final String issuerKeyId;

  ActiveAllowance({
    required this.allowanceId,
    required this.nonce,
    required this.maxAmountMinor,
    this.consumedMinor = 0,
    required this.mode,
    required this.notBefore,
    required this.expiresAt,
    required this.signatureB64,
    required this.issuerKeyId,
  });

  factory ActiveAllowance.fromJson(Map<String, dynamic> json) {
    return ActiveAllowance(
      allowanceId: json['allowance_id'] as String,
      nonce: json['nonce'] as String,
      maxAmountMinor: json['max_amount_minor'] as int,
      consumedMinor: json['consumed_minor'] as int? ?? 0,
      mode: json['mode'] as String,
      notBefore: json['not_before'] as int,
      expiresAt: json['expires_at'] as int,
      signatureB64: json['signature_b64'] as String,
      issuerKeyId: json['issuer_key_id'] as String,
    );
  }

  DateTime get expiryDateTime =>
      DateTime.fromMillisecondsSinceEpoch(expiresAt * 1000);

  bool get isExpired => DateTime.now().isAfter(expiryDateTime);
}

class DeviceResponse {
  final String deviceId;
  final String keyId;
  final String status;

  DeviceResponse({
    required this.deviceId,
    required this.keyId,
    required this.status,
  });

  factory DeviceResponse.fromJson(Map<String, dynamic> json) {
    return DeviceResponse(
      deviceId: json['device_id'] as String,
      keyId: json['key_id'] as String,
      status: json['status'] as String,
    );
  }
}

/// `GET /devices/keys/{key_id}` — a device public key the caller may not have
/// met yet. Cached so a payment can be verified while offline.
class DeviceKeyResponse {
  final String keyId;
  final String deviceId;

  /// Standard base64 of the 32-byte Ed25519 public key.
  final String publicKeyB64;
  final String status;
  final DateTime? validFrom;
  final DateTime? validTo;

  DeviceKeyResponse({
    required this.keyId,
    required this.deviceId,
    required this.publicKeyB64,
    required this.status,
    this.validFrom,
    this.validTo,
  });

  factory DeviceKeyResponse.fromJson(Map<String, dynamic> json) {
    return DeviceKeyResponse(
      keyId: json['key_id'] as String,
      deviceId: json['device_id'] as String,
      publicKeyB64: json['public_key_b64'] as String,
      status: json['status'] as String,
      validFrom: _parseRfc3339(json['valid_from']),
      validTo: _parseRfc3339(json['valid_to']),
    );
  }

  /// Whether this key may verify a payment at [now] (trusted server time).
  ///
  /// Mirrors the backend's key rules: revoked keys are never usable, retired
  /// keys remain usable only inside their bounded overlap window, and
  /// `valid_from`/`valid_to` are enforced when present. Unknown statuses fail
  /// closed.
  bool isUsableAt(DateTime now) {
    if (status != 'active' && status != 'retired') return false;
    final utcNow = now.toUtc();
    final from = validFrom;
    if (from != null && utcNow.isBefore(from.toUtc())) return false;
    final to = validTo;
    if (to != null && !utcNow.isBefore(to.toUtc())) return false;
    return true;
  }
}

DateTime? _parseRfc3339(Object? value) {
  if (value is! String || value.isEmpty) return null;
  return DateTime.tryParse(value);
}

class ChallengeResponse {
  final String challenge;
  final DateTime expiresAt;

  ChallengeResponse({required this.challenge, required this.expiresAt});

  factory ChallengeResponse.fromJson(Map<String, dynamic> json) {
    return ChallengeResponse(
      challenge: json['challenge'] as String,
      expiresAt: DateTime.parse(json['expires_at'] as String),
    );
  }
}

/// One issuer signing key from `GET /config/keys`.
class IssuerKey {
  /// Lower-case hex of the 8-byte `key_id`.
  final String keyId;

  /// Standard base64 of the 32-byte Ed25519 public key.
  final String publicKeyB64;
  final String algorithm;

  IssuerKey({
    required this.keyId,
    required this.publicKeyB64,
    required this.algorithm,
  });

  factory IssuerKey.fromJson(Map<String, dynamic> json) {
    return IssuerKey(
      keyId: json['key_id'] as String,
      publicKeyB64: json['public_key_b64'] as String,
      algorithm: json['algorithm'] as String? ?? 'ed25519',
    );
  }
}

/// `GET /config/keys` — the issuer keys plus the chain context every signed
/// payment must carry. Neither value may be hardcoded in the app.
class ConfigKeysResponse {
  final List<IssuerKey> keys;

  /// e.g. `ofpay-devnet`; bound into `ofpay_verify_qr`'s expectation.
  final String chainContext;

  ConfigKeysResponse({required this.keys, required this.chainContext});

  factory ConfigKeysResponse.fromJson(Map<String, dynamic> json) {
    return ConfigKeysResponse(
      keys: (json['keys'] as List)
          .map((k) => IssuerKey.fromJson(k as Map<String, dynamic>))
          .toList(),
      chainContext: json['chain_context'] as String,
    );
  }

  /// The issuer key with [keyId], or null when it is not currently published.
  IssuerKey? keyById(String keyId) {
    for (final key in keys) {
      if (key.keyId == keyId) return key;
    }
    return null;
  }
}

class SyncItemResult {
  final String txId;
  final String status;
  final String? chainStatus;
  final String? code;
  final String? reviewId;

  SyncItemResult({
    required this.txId,
    required this.status,
    this.chainStatus,
    this.code,
    this.reviewId,
  });

  factory SyncItemResult.fromJson(Map<String, dynamic> json) {
    return SyncItemResult(
      txId: json['tx_id'] as String,
      status: json['status'] as String,
      chainStatus: json['chain_status'] as String?,
      code: json['code'] as String?,
      reviewId: json['review_id'] as String?,
    );
  }
}

class SyncResponse {
  final String batchId;
  final List<SyncItemResult> items;

  SyncResponse({required this.batchId, required this.items});

  factory SyncResponse.fromJson(Map<String, dynamic> json) {
    return SyncResponse(
      batchId: json['batch_id'] as String,
      items: (json['items'] as List)
          .map((i) => SyncItemResult.fromJson(i as Map<String, dynamic>))
          .toList(),
    );
  }
}

class VerifyResponse {
  final bool valid;
  final String? txId;
  final String? code;

  VerifyResponse({required this.valid, this.txId, this.code});

  factory VerifyResponse.fromJson(Map<String, dynamic> json) {
    return VerifyResponse(
      valid: json['valid'] as bool,
      txId: json['tx_id'] as String?,
      code: json['code'] as String?,
    );
  }
}

class TransactionSummary {
  final String txId;
  final String direction; // sent | received | self
  final int amountMinor;
  final String currency;
  final String status;
  final String? chainStatus;
  final String? counterpartyWalletId;
  final int? createdAtDevice;
  final int? paymentExpiresAt;
  final DateTime? serverReceivedAt;
  final String? failureCode;

  TransactionSummary({
    required this.txId,
    required this.direction,
    required this.amountMinor,
    required this.currency,
    required this.status,
    this.chainStatus,
    this.counterpartyWalletId,
    this.createdAtDevice,
    this.paymentExpiresAt,
    this.serverReceivedAt,
    this.failureCode,
  });

  factory TransactionSummary.fromJson(Map<String, dynamic> json) {
    return TransactionSummary(
      txId: json['tx_id'] as String,
      direction: json['direction'] as String,
      amountMinor: json['amount_minor'] as int,
      currency: json['currency'] as String,
      status: json['status'] as String,
      chainStatus: json['chain_status'] as String?,
      counterpartyWalletId: json['counterparty_wallet_id'] as String?,
      createdAtDevice: json['created_at_device'] as int?,
      paymentExpiresAt: json['payment_expires_at'] as int?,
      serverReceivedAt: json['server_received_at'] != null
          ? DateTime.parse(json['server_received_at'] as String)
          : null,
      failureCode: json['failure_code'] as String?,
    );
  }

  String get formattedAmount {
    final prefix = direction == 'sent' ? '-' : '+';
    return '$prefix${PesewasDisplay.format(amountMinor)}';
  }
}

class TransactionsHistoryResponse {
  final List<TransactionSummary> transactions;
  final String? nextCursor;

  TransactionsHistoryResponse({required this.transactions, this.nextCursor});

  factory TransactionsHistoryResponse.fromJson(Map<String, dynamic> json) {
    return TransactionsHistoryResponse(
      transactions: (json['transactions'] as List)
          .map((t) => TransactionSummary.fromJson(t as Map<String, dynamic>))
          .toList(),
      nextCursor: json['next_cursor'] as String?,
    );
  }
}

class TransactionDetail {
  final String txId;
  final String direction;
  final String? batchId;
  final String? allowanceId;
  final String? senderWalletId;
  final String? recipientWalletId;
  final String? counterpartyWalletId;
  final String? senderDeviceId;
  final String? senderKeyId;
  final int amountMinor;
  final String currency;
  final int counter;
  final int? createdAtDevice;
  final int? paymentExpiresAt;
  final DateTime? serverReceivedAt;
  final String status;
  final String? chainStatus;
  final String? failureCode;

  TransactionDetail({
    required this.txId,
    required this.direction,
    this.batchId,
    this.allowanceId,
    this.senderWalletId,
    this.recipientWalletId,
    this.counterpartyWalletId,
    this.senderDeviceId,
    this.senderKeyId,
    required this.amountMinor,
    required this.currency,
    required this.counter,
    this.createdAtDevice,
    this.paymentExpiresAt,
    this.serverReceivedAt,
    required this.status,
    this.chainStatus,
    this.failureCode,
  });

  factory TransactionDetail.fromJson(Map<String, dynamic> json) {
    return TransactionDetail(
      txId: json['tx_id'] as String,
      direction: json['direction'] as String,
      batchId: json['batch_id'] as String?,
      allowanceId: json['allowance_id'] as String?,
      senderWalletId: json['sender_wallet_id'] as String?,
      recipientWalletId: json['recipient_wallet_id'] as String?,
      counterpartyWalletId: json['counterparty_wallet_id'] as String?,
      senderDeviceId: json['sender_device_id'] as String?,
      senderKeyId: json['sender_key_id'] as String?,
      amountMinor: json['amount_minor'] as int,
      currency: json['currency'] as String,
      counter: json['counter'] as int,
      createdAtDevice: json['created_at_device'] as int?,
      paymentExpiresAt: json['payment_expires_at'] as int?,
      serverReceivedAt: json['server_received_at'] != null
          ? DateTime.parse(json['server_received_at'] as String)
          : null,
      status: json['status'] as String,
      chainStatus: json['chain_status'] as String?,
      failureCode: json['failure_code'] as String?,
    );
  }
}

class BlockchainTransactionResponse {
  final String txId;
  final String state;
  final String chainStatus;
  final String? blockchainTxHash;
  final int? blockNumber;
  final DateTime? confirmedAt;

  BlockchainTransactionResponse({
    required this.txId,
    required this.state,
    required this.chainStatus,
    this.blockchainTxHash,
    this.blockNumber,
    this.confirmedAt,
  });

  factory BlockchainTransactionResponse.fromJson(Map<String, dynamic> json) {
    return BlockchainTransactionResponse(
      txId: json['tx_id'] as String,
      state: json['state'] as String,
      chainStatus: json['chain_status'] as String,
      blockchainTxHash: json['blockchain_tx_hash'] as String?,
      blockNumber: json['block_number'] as int?,
      confirmedAt: json['confirmed_at'] != null
          ? DateTime.parse(json['confirmed_at'] as String)
          : null,
    );
  }
}

/// Helper for formatting integer pesewas as "GH₵ 1,280.50"
class PesewasDisplay {
  static String format(int minor) {
    final isNegative = minor < 0;
    final abs = minor.abs();
    final cedis = abs ~/ 100;
    final pesewas = abs % 100;
    final formatter = NumberFormat('#,##0');
    final sign = isNegative ? '-' : '';
    return '${sign}GH₵ ${formatter.format(cedis)}.${pesewas.toString().padLeft(2, '0')}';
  }
}
