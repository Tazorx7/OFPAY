import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/services/server_clock.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  group('ServerClock (A4)', () {
    test('advances monotonically even if the device clock is rolled back', () {
      var wall = DateTime.utc(2026, 12, 10, 12);
      var monotonic = 1000;
      final clock = ServerClock(
        wallClock: () => wall,
        monotonicMs: () => monotonic,
      );

      clock.record(wall);
      wall = wall.subtract(const Duration(days: 30));
      monotonic = 2000;

      expect(
        clock.effectiveServerNow,
        DateTime.utc(2026, 12, 10, 12, 0, 1),
      );
    });

    test('is unsynced until a server time is recorded', () {
      expect(ServerClock().effectiveServerNow, isNull);
    });

    test('rejects a rolled-back wall clock after a relaunch', () {
      final syncedAt = DateTime.utc(2026, 12, 10, 12);
      final syncWallMs = syncedAt.millisecondsSinceEpoch;
      final clock = ServerClock(
        wallClock: () => syncedAt.subtract(const Duration(days: 30)),
        monotonicMs: () => 250,
      );

      // The monotonic reading came from a previous process, so it is ignored.
      clock.restore(
        serverTime: syncedAt,
        monotonicMs: 5000,
        wallMs: syncWallMs,
        sessionId: 'previous-process',
      );

      expect(clock.effectiveServerNow, isNull);
    });

    test('trusts forward wall-clock movement after a relaunch', () {
      final syncedAt = DateTime.utc(2026, 12, 10, 12);
      final clock = ServerClock(
        wallClock: () => syncedAt.add(const Duration(hours: 2)),
        monotonicMs: () => 250,
      );

      clock.restore(
        serverTime: syncedAt,
        monotonicMs: 5000,
        wallMs: syncedAt.millisecondsSinceEpoch,
        sessionId: 'previous-process',
      );

      expect(
        clock.effectiveServerNow,
        syncedAt.add(const Duration(hours: 2)),
      );
    });
  });

  group('Expired payment vs server time (A4)', () {
    test('an expired payment is rejected when the device clock is rolled back',
        () async {
      final serverNow = DateTime.utc(2026, 12, 10, 12);
      var wall = serverNow;
      final clock = ServerClock(
        wallClock: () => wall,
        monotonicMs: () => 1000,
      );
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

      // The attacker winds the device clock back so the old payment looks new.
      wall = serverNow.subtract(const Duration(days: 30));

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
