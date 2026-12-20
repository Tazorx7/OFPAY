import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  group('Receiver verification tests', () {
    late WalletState walletState;

    setUp(() async {
      walletState = WalletState();
      await walletState.login(phoneE164: '', password: '');
    });

    PaymentQrPayload payment({
      required String txId,
      String? recipientWallet,
      String signature = 'ed25519_sig_valid',
      DateTime? timestamp,
    }) {
      return PaymentQrPayload(
        transactionId: txId,
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Kwame Mensah',
        recipientWallet: recipientWallet ?? walletState.walletId!,
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 1,
        timestamp: timestamp ?? DateTime.now(),
        signature: signature,
      );
    }

    test('valid payment passes verification', () async {
      final payload = payment(txId: 'tx_unique_valid_001');
      final result = await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isTrue);
    });

    test('payment addressed to another wallet fails verification', () async {
      final payload = payment(
        txId: 'tx_wrong_recipient_001',
        recipientWallet: 'w_other',
      );
      final result = await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
      expect(walletState.error, contains('different wallet'));
    });

    test('invalid signature fails verification', () async {
      final payload = payment(
        txId: 'tx_bad_sig_002',
        signature: 'invalid_tampered_signature',
      );
      final result = await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
    });

    test('expired payment fails verification', () async {
      final payload = payment(
        txId: 'tx_expired_003',
        timestamp: DateTime.now().subtract(const Duration(days: 10)),
      );
      final result = await walletState.verifyIncomingPayment(payload.encode());
      expect(result, isFalse);
    });

    test('accepted transaction cannot be replayed', () async {
      final payload = payment(txId: 'tx_replayed_001');
      expect(
        await walletState.acceptIncomingPayment(payload.encode(), payload),
        isTrue,
      );

      expect(
        await walletState.verifyIncomingPayment(payload.encode()),
        isFalse,
      );
      expect(walletState.error, contains('already been accepted'));
      expect(
        await walletState.acceptIncomingPayment(payload.encode(), payload),
        isFalse,
      );
    });

    test('accepting records the payment locally without server sync', () async {
      final payload = payment(txId: 'tx_accepted_local_001');
      expect(
        await walletState.acceptIncomingPayment(payload.encode(), payload),
        isTrue,
      );
      expect(walletState.transactions, hasLength(1));
      expect(walletState.transactions.first.isOutgoing, isFalse);
      expect(walletState.transactions.first.id, payload.transactionId);
    });
  });
}
