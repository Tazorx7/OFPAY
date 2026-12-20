import 'dart:convert';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'package:ofpay_mobile/core/api_client.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/services/auth_service.dart';
import 'package:ofpay_mobile/services/device_signer.dart';
import 'package:ofpay_mobile/services/wallet_service.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('TokenStorage (E8)', () {
    setUp(() {
      SharedPreferences.setMockInitialValues({});
      FlutterSecureStorage.setMockInitialValues({});
    });

    test('migrates legacy SharedPreferences values and wipes plaintext',
        () async {
      SharedPreferences.setMockInitialValues({
        'ofpay_auth_token': 'legacy_token',
        'ofpay_user_id': 'user_legacy',
        'ofpay_wallet_id': 'wallet_legacy',
      });
      FlutterSecureStorage.setMockInitialValues({});

      final storage = TokenStorage();
      await storage.init();

      expect(storage.token, 'legacy_token');
      expect(storage.userId, 'user_legacy');
      expect(storage.walletId, 'wallet_legacy');
      const secure = FlutterSecureStorage();
      expect(await secure.read(key: 'ofpay_auth_token'), 'legacy_token');
      final prefs = await SharedPreferences.getInstance();
      expect(prefs.containsKey('ofpay_auth_token'), isFalse);
      expect(prefs.containsKey('ofpay_user_id'), isFalse);
      expect(prefs.containsKey('ofpay_wallet_id'), isFalse);
    });

    test('save and clear keep secure storage and cache in sync', () async {
      final storage = TokenStorage();
      await storage.init();
      expect(storage.isSignedIn, isFalse);

      await storage.save('t', 'u', 'w');
      const secure = FlutterSecureStorage();
      expect(await secure.read(key: 'ofpay_auth_token'), 't');
      expect(storage.token, 't');
      expect(storage.isSignedIn, isTrue);

      await storage.clear();
      expect(await secure.read(key: 'ofpay_auth_token'), isNull);
      expect(storage.token, isNull);
      expect(storage.isSignedIn, isFalse);
    });
  });

  group('Session restore (#6)', () {
    late DateTime serverNow;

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
          'error': {'code': 'INTERNAL', 'message': 'unavailable'},
          'meta': {'request_id': 'req_err', 'server_time': iso(serverNow)},
        }),
        503,
        headers: {'content-type': 'application/json'},
      );
    }

    Map<String, dynamic> activeAllowance() {
      final nowSeconds = serverNow.millisecondsSinceEpoch ~/ 1000;
      return {
        'allowance_id': '11111111-1111-4111-8111-111111111111',
        'nonce': base64Encode(List<int>.filled(32, 7)),
        'max_amount_minor': 3000,
        'consumed_minor': 400,
        'mode': 'multi_spend',
        'not_before': nowSeconds - 300,
        'expires_at': nowSeconds + 7200,
        'signature_b64': base64Encode(List<int>.filled(64, 9)),
        'issuer_key_id': '0011223344556677',
      };
    }

    MockClient mockBackend({bool available = true}) {
      return MockClient((request) async {
        if (!available) return failure();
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
              'keys': [
                {
                  'key_id': '0011223344556677',
                  'public_key_b64': base64Encode(List<int>.filled(32, 5)),
                  'algorithm': 'ed25519',
                },
              ],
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
          default:
            return failure();
        }
      });
    }

    setUp(() {
      SharedPreferences.setMockInitialValues({});
      FlutterSecureStorage.setMockInitialValues({});
      serverNow = DateTime.utc(2026, 12, 20, 12);
    });

    test('restores identity, wallet, config and allowance after login',
        () async {
      const secure = FlutterSecureStorage();
      final signer = DeviceSigner(storage: secure);
      final deviceId = await signer.deviceId;
      await signer.publicKeyHex;
      await signer.markEnrolled('0011223344556677');

      final firstApi = ApiClient(
        client: mockBackend(),
        baseUrl: 'http://test.local',
      );
      final firstAuth = AuthService(
        client: firstApi,
        storage: TokenStorage(),
      );
      final firstState = WalletState(
        authService: firstAuth,
        walletService: WalletService(client: firstApi),
        deviceSigner: signer,
      );
      firstApi.onServerTime = firstState.recordServerTime;
      await firstState.login(phoneE164: '+233200000001', password: 'secret');
      expect(firstState.isSignedIn, isTrue);

      // A fresh process: new client, state and token storage over the same
      // secure storage.
      final secondApi = ApiClient(
        client: mockBackend(),
        baseUrl: 'http://test.local',
      );
      final secondAuth = AuthService(
        client: secondApi,
        storage: TokenStorage(),
      );
      final restored = WalletState(
        authService: secondAuth,
        walletService: WalletService(client: secondApi),
        deviceSigner: signer,
      );
      secondApi.onServerTime = restored.recordServerTime;

      expect(await restored.restoreSession(), isTrue);
      expect(restored.isSignedIn, isTrue);
      expect(restored.userId, '22222222-2222-4222-8222-222222222222');
      expect(restored.walletId, '33333333-3333-4333-8333-333333333333');
      expect(restored.walletBalance, const Pesewas(100000));
      expect(secondApi.authToken, 'token_1');
      expect(restored.chainContext, 'ofpay-devnet');
      expect(restored.issuerKeys.map((k) => k.keyId), ['0011223344556677']);
      expect(restored.allowance.id, '11111111-1111-4111-8111-111111111111');
      expect(restored.allowance.spentAmount, const Pesewas(400));
      expect(restored.allowance.isSigned, isTrue);
      expect(restored.deviceId, deviceId);

      final prefs = await SharedPreferences.getInstance();
      expect(prefs.containsKey('ofpay_auth_token'), isFalse);
    });

    test('keeps the session signed in when the network is unavailable',
        () async {
      final firstApi = ApiClient(
        client: mockBackend(),
        baseUrl: 'http://test.local',
      );
      final firstAuth = AuthService(
        client: firstApi,
        storage: TokenStorage(),
      );
      final firstState = WalletState(
        authService: firstAuth,
        walletService: WalletService(client: firstApi),
      );
      firstApi.onServerTime = firstState.recordServerTime;
      await firstState.login(phoneE164: '+233200000001', password: 'secret');

      final offlineApi = ApiClient(
        client: mockBackend(available: false),
        baseUrl: 'http://test.local',
      );
      final offlineAuth = AuthService(
        client: offlineApi,
        storage: TokenStorage(),
      );
      final restored = WalletState(
        authService: offlineAuth,
        walletService: WalletService(client: offlineApi),
      );
      expect(await restored.restoreSession(), isTrue);
      expect(restored.isSignedIn, isTrue);
      expect(restored.userId, '22222222-2222-4222-8222-222222222222');
      expect(restored.walletId, '33333333-3333-4333-8333-333333333333');
      expect(offlineApi.authToken, 'token_1');
    });

    test('signOut clears token, device seed and in-memory state', () async {
      const secure = FlutterSecureStorage();
      final signer = DeviceSigner(storage: secure);
      final deviceId = await signer.deviceId;
      await signer.publicKeyHex;
      await signer.markEnrolled('0011223344556677');

      final api = ApiClient(
        client: mockBackend(),
        baseUrl: 'http://test.local',
      );
      final auth = AuthService(client: api, storage: TokenStorage());
      final state = WalletState(
        authService: auth,
        walletService: WalletService(client: api),
        deviceSigner: signer,
      );
      api.onServerTime = state.recordServerTime;
      await state.login(phoneE164: '+233200000001', password: 'secret');
      expect(state.deviceId, deviceId);
      expect(await secure.read(key: 'ofpay_auth_token'), 'token_1');
      expect(await secure.read(key: 'ofpay_device_seed'), isNotNull);

      await state.signOut();

      expect(state.isSignedIn, isFalse);
      expect(state.userId, isNull);
      expect(state.walletId, isNull);
      expect(state.deviceId, isEmpty);
      expect(state.allowance.isSigned, isFalse);
      expect(state.walletBalance, Pesewas.zero);
      expect(api.authToken, isNull);
      expect(await signer.isEnrolled, isFalse);
      expect(await signer.readPublicKeyHex(), isNull);
      expect(await secure.read(key: 'ofpay_auth_token'), isNull);
      expect(await secure.read(key: 'ofpay_device_seed'), isNull);
      expect(await secure.read(key: 'ofpay_device_id'), isNull);
    });
  });
}
