import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/services/server_clock.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  group('ServerClock (A4)', () {
    test('advances monotonically', () {
      var monotonic = 1000;
      final clock = ServerClock(monotonicMs: () => monotonic);
      final syncedAt = DateTime.utc(2026, 12, 10, 12);

      clock.record(syncedAt);
      monotonic = 2000;

      expect(
        clock.effectiveServerNow,
        DateTime.utc(2026, 12, 10, 12, 0, 1),
      );
    });

    test('is unsynced until a server time is recorded', () {
      expect(ServerClock().effectiveServerNow, isNull);
    });

    test('discards a persisted anchor from a previous process', () {
      final syncedAt = DateTime.utc(2026, 12, 10, 12);
      final clock = ServerClock(monotonicMs: () => 250);

      // The monotonic reading came from a previous process, so the wall clock
      // must not be used to advance the anchor.
      clock.restore(
        serverTime: syncedAt,
        monotonicMs: 5000,
        sessionId: 'previous-process',
      );

      expect(clock.effectiveServerNow, isNull);
    });

    test('requires a fresh server time after a relaunch', () {
      final syncedAt = DateTime.utc(2026, 12, 10, 12);
      final clock = ServerClock(monotonicMs: () => 250);

      clock.restore(
        serverTime: syncedAt,
        monotonicMs: 5000,
        sessionId: 'previous-process',
      );
      expect(clock.effectiveServerNow, isNull);

      // A fresh API response re-anchors the clock in this process.
      clock.record(DateTime.utc(2026, 12, 10, 14));
      expect(clock.effectiveServerNow, DateTime.utc(2026, 12, 10, 14));
    });
  });

  group('Expired payment vs server time (A4)', () {
    test('an expired payment is rejected when the device clock is rolled back',
        () async {
      final serverNow = DateTime.utc(2026, 12, 10, 12);
      final clock = ServerClock(monotonicMs: () => 1000);
      final walletState = WalletState(serverClock: clock, demoMode: true);
      await walletState.login(phoneE164: '', password: '');
      walletState.recordServerTime(serverNow);

      // Signed ten days ago; the seven-day payment window has closed.
      final payload = PaymentQrPayload(
        transactionId: 'tx_expired_server_clock',
        senderWallet: 'w_sender_1',
        senderDevice: 'dev_sender_1',
        senderName: 'Kwame Mensah',
        recipientWallet: walletState.walletId!,
        amount: const Pesewas(2500),
        allowanceId: 'allw_valid_1',
        counter: 30,
        timestamp: serverNow.subtract(const Duration(days: 10)),
        signature: 'ed25519_sig_valid',
      );

      // The device wall clock cannot influence the server-time check.
      expect(
        clock.effectiveServerNow!
            .isBefore(payload.timestamp.add(const Duration(days: 7))),
        isFalse,
      );
      expect(
        await walletState.verifyIncomingPayment(payload.encode()),
        isFalse,
      );
    });
  });
}
