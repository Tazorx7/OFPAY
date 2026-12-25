import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  group('Receiver verification tests', () {
    late WalletState walletState;

    setUp(() async {
      walletState = WalletState(demoMode: true);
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

    test('legacy demo payload decodes only in explicit demo mode', () async {
      final payload = payment(txId: 'tx_demo_decode_001');
      final decoded = await walletState.readPaymentPayload(payload.encode());
      expect(decoded?.transactionId, 'tx_demo_decode_001');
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

  group('Unsigned payment paths fail closed outside demo mode', () {
    test('unsigned payment verification and creation are refused', () async {
      final state = WalletState();
      state.forceSignedInForTest('user_real', 'w_real', 'dev_real');

      final payload = PaymentQrPayload(
        transactionId: 'tx_unsigned_001',
        senderWallet: 'w_sender',
        senderDevice: 'dev_sender',
        senderName: 'Sender',
        recipientWallet: 'w_real',
        amount: const Pesewas(2500),
        allowanceId: 'allw_1',
        counter: 1,
        timestamp: DateTime.now(),
        signature: 'ed25519_sig_valid',
      );

      expect(await state.verifyIncomingPayment(payload.encode()), isFalse);
      expect(state.error, contains('engine'));

      // Legacy unsigned QR decoding and wallet-card fallback also fail closed.
      final decoded = await state.readPaymentPayload(payload.encode());
      expect(decoded, isNull);
      expect(state.error, contains('engine'));
      final card = await state.readWalletCard(
        'OFPAY_RECV:w_real:dev_real:Receiver',
      );
      expect(card, isNull);

      await expectLater(
        state.createPaymentPayload(
          recipientWallet: 'w_recipient',
          recipientName: 'Recipient',
          amount: const Pesewas(100),
        ),
        throwsA(isA<StateError>()),
      );
    });

    test('demo login is refused outside demo mode', () async {
      final state = WalletState();
      await expectLater(
        state.login(phoneE164: '', password: ''),
        throwsA(isA<StateError>()),
      );
    });
  });
}
