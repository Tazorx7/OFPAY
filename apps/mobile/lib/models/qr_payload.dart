import '../core/currency.dart';

class RecipientQrPayload {
  final String walletId;
  final String deviceId;
  final String recipientName;

  const RecipientQrPayload({
    required this.walletId,
    required this.deviceId,
    required this.recipientName,
  });

  String get shortenedId {
    if (deviceId.length <= 16) return deviceId;
    return '${deviceId.substring(0, 8)}…${deviceId.substring(deviceId.length - 4)}';
  }

  String encode() => 'OFPAY_RECV:$walletId:$deviceId:$recipientName';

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
  });

  String get shortenedReceipt {
    if (transactionId.length <= 16) return transactionId;
    return '${transactionId.substring(0, 7)}…${transactionId.substring(transactionId.length - 4)}';
  }

  String encode() {
    return 'OFPAY_PAY:1.0:${transactionId.trim()}:${senderWallet.trim()}:${senderDevice.trim()}:${senderName.trim()}:${recipientWallet.trim()}:${amount.amount}:${allowanceId.trim()}:$counter:${timestamp.millisecondsSinceEpoch}:$signature';
  }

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
