import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  group('Receiver verification tests', () {
    late WalletState walletState;

    setUp(() {
      walletState = WalletState();
    });

    test('valid payment passes verification', () async {
      final payload = PaymentQrPayload(
        transactionId: 'tx_unique_valid_001',
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Kwame Mensah',
        recipientWallet: walletState.walletId ?? '',
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 1,
        timestamp: DateTime.now(),
        signature: 'ed25519_sig_valid',
      );

      final result =
          await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isTrue);
    });

    test('invalid signature fails verification', () async {
      final payload = PaymentQrPayload(
        transactionId: 'tx_bad_sig_002',
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Kwame Mensah',
        recipientWallet: walletState.walletId ?? '',
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 2,
        timestamp: DateTime.now(),
        signature: 'invalid_tampered_signature',
      );

      final result =
          await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
    });

    test('expired allowance fails verification', () async {
      final payload = PaymentQrPayload(
        transactionId: 'tx_expired_003',
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Kwame Mensah',
        recipientWallet: walletState.walletId ?? '',
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 3,
        timestamp: DateTime.now().subtract(const Duration(days: 10)),
        signature: 'ed25519_sig_valid',
      );

      final result =
          await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
    });

    test('replayed transaction ID fails verification', () async {
      final payload = PaymentQrPayload(
        transactionId: 'tx_91b2e04d0001', // Already in walletState seen set!
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Ama Asante',
        recipientWallet: walletState.walletId ?? '',
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 4,
        timestamp: DateTime.now(),
        signature: 'ed25519_sig_valid',
      );

      final result =
          await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
    });
  });
}
