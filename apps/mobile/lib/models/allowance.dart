import '../core/currency.dart';
import '../core/encoding.dart';

/// The device's current offline spending allowance.
///
/// Besides the display fields (max/spent/expiry) this carries the *signed*
/// allowance material exactly as the issuer returned it, because
/// `ofpay_allowance_hash` and `ofpay_encode_qr` must be fed the same bytes the
/// server signed. Never rewrite [nonceB64], [notBefore], [expiresAt] or [mode]:
/// they are covered by [signatureB64].
class OfflineAllowance {
  final String id;
  final Pesewas maxAmount;
  final Pesewas spentAmount;
  final DateTime expiry;
  final String deviceId;

  /// Standard base64 of the 32-byte nonce (`''` until an allowance is issued).
  final String nonceB64;

  /// Standard base64 of the issuer's 64-byte signature (`''` before issuance).
  final String signatureB64;

  /// Lower-case hex of the issuer's 8-byte `key_id`.
  final String issuerKeyId;

  /// Unix seconds; part of the signed bytes.
  final int notBefore;

  /// `multi_spend` or `single_use`; part of the signed bytes.
  final String mode;

  const OfflineAllowance({
    required this.id,
    required this.maxAmount,
    required this.spentAmount,
    required this.expiry,
    required this.deviceId,
    this.nonceB64 = '',
    this.signatureB64 = '',
    this.issuerKeyId = '',
    this.notBefore = 0,
    this.mode = 'multi_spend',
  });

  Pesewas get availableAmount {
    final remaining = maxAmount.amount - spentAmount.amount;
    return Pesewas(remaining > 0 ? remaining : 0);
  }

  double get remainingFraction {
    if (maxAmount.amount == 0) return 0.0;
    return (availableAmount.amount / maxAmount.amount).clamp(0.0, 1.0);
  }

  bool get isExpired => DateTime.now().isAfter(expiry);

  /// Unix seconds of [expiry].
  int get expiresAtSeconds => expiry.millisecondsSinceEpoch ~/ 1000;

  /// True when this allowance can be bound into a signed payment.
  bool get isSigned =>
      signatureB64.isNotEmpty && nonceB64.isNotEmpty && issuerKeyId.isNotEmpty;

  /// The engine's `Allowance` JSON (see `docs/FFI.md` §7).
  ///
  /// [walletIdHex], [deviceIdHex] and [keyIdHex] are the hex ids of the
  /// allowance holder; they are covered by the issuer signature, so they must
  /// be the ids in force when the allowance was issued.
  Map<String, Object?> toEngineJson({
    required String walletIdHex,
    required String deviceIdHex,
    required String keyIdHex,
  }) {
    return {
      'schema_version': 1,
      'issuer_key_id': issuerKeyId,
      'allowance_id': uuidToHex16(id),
      'nonce': base64ToHex(nonceB64),
      'wallet_id': walletIdHex,
      'device_id': deviceIdHex,
      'key_id': keyIdHex,
      'max_amount_minor': maxAmount.amount,
      'currency': 'GHS',
      'not_before': notBefore,
      'expires_at': expiresAtSeconds,
      'mode': mode,
    };
  }

  OfflineAllowance copyWith({
    String? id,
    Pesewas? maxAmount,
    Pesewas? spentAmount,
    DateTime? expiry,
    String? deviceId,
    String? nonceB64,
    String? signatureB64,
    String? issuerKeyId,
    int? notBefore,
    String? mode,
  }) {
    return OfflineAllowance(
      id: id ?? this.id,
      maxAmount: maxAmount ?? this.maxAmount,
      spentAmount: spentAmount ?? this.spentAmount,
      expiry: expiry ?? this.expiry,
      deviceId: deviceId ?? this.deviceId,
      nonceB64: nonceB64 ?? this.nonceB64,
      signatureB64: signatureB64 ?? this.signatureB64,
      issuerKeyId: issuerKeyId ?? this.issuerKeyId,
      notBefore: notBefore ?? this.notBefore,
      mode: mode ?? this.mode,
    );
  }
}
