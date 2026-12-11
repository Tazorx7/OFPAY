import '../core/currency.dart';
import '../core/encoding.dart';

/// A recipient wallet card.
///
/// When [qrHex] is set the card is a real `OFPAYW1` payload produced by
/// `ofpay_encode_wallet_id_qr`: canonical CBOR, signed by the recipient device,
/// carrying `wallet_id`, `device_id`, `key_id` and `expires_at`. When it is
/// empty (no engine, or not enrolled yet) [encode] falls back to the legacy
/// unsigned `OFPAY_RECV:` string so the receive screen still renders.
class RecipientQrPayload {
  /// Canonical dashed UUID of the wallet.
  final String walletId;

  /// Canonical dashed UUID of the recipient device.
  final String deviceId;

  final String recipientName;

  /// Lower-case hex of the recipient device's 8-byte `key_id` (`''` if unknown).
  final String keyIdHex;

  /// Unix seconds the card stops being valid (`0` if unknown).
  final int expiresAt;

  /// Hex of the signed `OFPAYW1` QR bytes (`''` for the unsigned fallback).
  final String qrHex;

  const RecipientQrPayload({
    required this.walletId,
    required this.deviceId,
    required this.recipientName,
    this.keyIdHex = '',
    this.expiresAt = 0,
    this.qrHex = '',
  });

  /// Builds a card from the 16-byte hex fields carried inside an `OFPAYW1` QR.
  factory RecipientQrPayload.fromCard({
    required String walletIdHex,
    required String deviceIdHex,
    required String keyIdHex,
    required int expiresAt,
    required String qrHex,
    String recipientName = '',
  }) {
    return RecipientQrPayload(
      walletId: hex16ToUuid(walletIdHex),
      deviceId: hex16ToUuid(deviceIdHex),
      recipientName: recipientName,
      keyIdHex: keyIdHex,
      expiresAt: expiresAt,
      qrHex: qrHex,
    );
  }

  bool get isSignedCard => qrHex.isNotEmpty;

  String get shortenedId {
    if (deviceId.length <= 16) return deviceId;
    return '${deviceId.substring(0, 8)}…${deviceId.substring(deviceId.length - 4)}';
  }

  /// The QR content: the signed `OFPAYW1` hex when available.
  String encode() => qrHex.isNotEmpty
      ? qrHex
      : 'OFPAY_RECV:$walletId:$deviceId:$recipientName';

  /// Legacy unsigned card parser. Signed cards must be decoded with
  /// `ofpay_decode_wallet_id_qr` / `ofpay_verify_wallet_id_qr` via the engine.
  static RecipientQrPayload? decode(String raw) {
    if (!raw.startsWith('OFPAY_RECV:')) return null;
    final parts = raw.split(':');
    if (parts.length < 4) return null;
    return RecipientQrPayload(
      walletId: parts[1],
      deviceId: parts[2],
      recipientName: parts[3],
    );
  }
}

class PaymentQrPayload {
  final String transactionId;
  final String senderWallet;
  final String senderDevice;
  final String senderName;
  final String recipientWallet;
  final Pesewas amount;
  final String allowanceId;
  final int counter;
  final DateTime timestamp;
  final String signature;

  /// Hex of the signed `OFPAY1` QR bytes from `ofpay_encode_qr` (`''` when the
  /// payment was built without the engine).
  final String qrHex;

  const PaymentQrPayload({
    required this.transactionId,
    required this.senderWallet,
    required this.senderDevice,
    required this.senderName,
    required this.recipientWallet,
    required this.amount,
    required this.allowanceId,
    required this.counter,
    required this.timestamp,
    required this.signature,
    this.qrHex = '',
  });

  String get shortenedReceipt {
    if (transactionId.length <= 16) return transactionId;
    return '${transactionId.substring(0, 7)}…${transactionId.substring(transactionId.length - 4)}';
  }

  /// The QR content: the signed `OFPAY1` hex when available.
  String encode() => qrHex.isNotEmpty ? qrHex : _legacyEncode();

  String _legacyEncode() {
    return 'OFPAY_PAY:1.0:${transactionId.trim()}:${senderWallet.trim()}:${senderDevice.trim()}:${senderName.trim()}:${recipientWallet.trim()}:${amount.amount}:${allowanceId.trim()}:$counter:${timestamp.millisecondsSinceEpoch}:$signature';
  }

  /// Legacy unsigned payment parser, used only by the no-engine demo path.
  static PaymentQrPayload? decode(String raw) {
    if (!raw.startsWith('OFPAY_PAY:')) return null;
    final parts = raw.split(':');
    if (parts.length < 12) return null;
    try {
      return PaymentQrPayload(
        transactionId: parts[2],
        senderWallet: parts[3],
        senderDevice: parts[4],
        senderName: parts[5],
        recipientWallet: parts[6],
        amount: Pesewas(int.parse(parts[7])),
        allowanceId: parts[8],
        counter: int.parse(parts[9]),
        timestamp: DateTime.fromMillisecondsSinceEpoch(int.parse(parts[10])),
        signature: parts[11],
      );
    } catch (_) {
      return null;
    }
  }
}

class ReceiverVerificationResult {
  final bool signatureValid;
  final bool allowanceGenuineAndNotExpired;
  final bool amountWithinAllowance;
  final bool notSeenBefore;

  const ReceiverVerificationResult({
    required this.signatureValid,
    required this.allowanceGenuineAndNotExpired,
    required this.amountWithinAllowance,
    required this.notSeenBefore,
  });

  bool get allPassed =>
      signatureValid &&
      allowanceGenuineAndNotExpired &&
      amountWithinAllowance &&
      notSeenBefore;

  String? get firstFailureMessage {
    if (!signatureValid) return 'Signature is invalid';
    if (!allowanceGenuineAndNotExpired) {
      return 'Sender allowance is expired or invalid';
    }
    if (!amountWithinAllowance) {
      return 'Amount exceeds remaining sender allowance';
    }
    if (!notSeenBefore) return 'Payment has already been seen on this device';
    return null;
  }
}
