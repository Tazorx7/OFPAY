import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'package:ofpay_mobile/core/api_client.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/services/auth_service.dart';
import 'package:ofpay_mobile/services/wallet_service.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('Allowance refresh preserves server consumption and local spend', () {
    late DateTime serverNow;
    late int serverConsumed;
    late WalletState state;

    String iso(DateTime t) => t.toUtc().toIso8601String();

    http.Response ok(Map<String, dynamic> data) {
      return http.Response(
        jsonEncode({
          'data': data,
          'meta': {'request_id': 'req_1', 'server_time': iso(serverNow)},
        }),
        200,
        headers: {'content-type': 'application/json'},
      );
    }

    http.Response failure() {
      return http.Response(
        jsonEncode({
          'error': {'code': 'INTERNAL', 'message': 'temporarily unavailable'},
          'meta': {'request_id': 'req_err', 'server_time': iso(serverNow)},
        }),
        503,
        headers: {'content-type': 'application/json'},
      );
    }

    Map<String, dynamic> activeAllowance() {
      final notBeforeSeconds =
          serverNow.subtract(const Duration(minutes: 5)).millisecondsSinceEpoch;
      final expiresAtSeconds =
          serverNow.add(const Duration(hours: 2)).millisecondsSinceEpoch;
      final notBefore = notBeforeSeconds ~/ 1000;
      final expiresAt = expiresAtSeconds ~/ 1000;
      return {
        'allowance_id': '11111111-1111-4111-8111-111111111111',
        'nonce': base64Encode(List<int>.filled(32, 7)),
        'max_amount_minor': 3000,
        'consumed_minor': serverConsumed,
        'mode': 'multi_spend',
        'not_before': notBefore,
        'expires_at': expiresAt,
        'signature_b64': base64Encode(List<int>.filled(64, 9)),
        'issuer_key_id': '0011223344556677',
      };
    }

    setUp(() async {
      SharedPreferences.setMockInitialValues({});
      FlutterSecureStorage.setMockInitialValues({});
      serverNow = DateTime.utc(2026, 12, 20, 12);
      serverConsumed = 400;

      final client = MockClient((request) async {
        switch (request.url.path) {
          case '/auth/login':
            return ok({
              'user_id': '22222222-2222-4222-8222-222222222222',
              'wallet_id': '33333333-3333-4333-8333-333333333333',
              'token': 'token_1',
              'expires_at': iso(serverNow.add(const Duration(days: 1))),
            });
          case '/wallets/me':
            return ok({
              'wallet_id': '33333333-3333-4333-8333-333333333333',
              'available_minor': 100000,
              'reserved_minor': 3000,
              'version': 1,
            });
          case '/config/keys':
            return ok({
              'keys': <Map<String, dynamic>>[],
              'chain_context': 'ofpay-devnet',
            });
          case '/allowances/active':
            return ok({
              'allowances': [activeAllowance()],
            });
          case '/transactions':
            return ok({
              'transactions': <Map<String, dynamic>>[],
              'next_cursor': null,
            });
          case '/transactions/sync':
            return failure();
          default:
            return failure();
        }
      });

      final api = ApiClient(client: client, baseUrl: 'http://test.local');
      final auth = AuthService(client: api, storage: TokenStorage());
      await auth.storage.init();
      state = WalletState(
        authService: auth,
        walletService: WalletService(client: api),
      );
      api.onServerTime = state.recordServerTime;
      await state.login(phoneE164: '+233200000001', password: 'secret');
    });

    test('hydrates signed fields and consumed total', () async {
      final allowance = state.allowance;
      expect(allowance.id, '11111111-1111-4111-8111-111111111111');
      expect(allowance.spentAmount, const Pesewas(400));
      expect(allowance.availableAmount, const Pesewas(2600));
      expect(allowance.isSigned, isTrue);
      expect(allowance.nonceB64, isNotEmpty);
      expect(allowance.signatureB64, isNotEmpty);
      expect(allowance.issuerKeyId, '0011223344556677');
      expect(allowance.mode, 'multi_spend');
      expect(allowance.notBefore, greaterThan(0));
      expect(allowance.deviceId, 'dev_sim');
    });

    test('refresh keeps unsynced local spend when the server lags', () async {
      final payload = PaymentQrPayload(
        transactionId: 'tx_local_pending_1',
        senderWallet: state.walletId!,
        senderDevice: state.deviceId,
        senderName: state.userName,
        recipientWallet: '44444444-4444-4444-8444-444444444444',
        amount: const Pesewas(100),
        allowanceId: state.allowance.id,
        counter: 1,
        timestamp: serverNow,
        signature: 'sig',
      );
      await state.recordOutgoingPayment(payload, 'Recipient');
      expect(state.allowance.spentAmount, const Pesewas(500));

      // Sync failed, so the server still reports only 400 consumed.
      serverConsumed = 400;
      await state.refresh();
      expect(state.allowance.spentAmount, const Pesewas(500));
      expect(state.allowance.isSigned, isTrue);

      // Once the server catches up, the larger server total wins.
      serverConsumed = 900;
      await state.refresh();
      expect(state.allowance.spentAmount, const Pesewas(900));
    });
  });
}
