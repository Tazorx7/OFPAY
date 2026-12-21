import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'package:ofpay_mobile/core/api_client.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/allowance.dart';
import 'package:ofpay_mobile/models/api_models.dart';
import 'package:ofpay_mobile/models/qr_payload.dart';
import 'package:ofpay_mobile/models/sync_outcome.dart';
import 'package:ofpay_mobile/models/transaction.dart';
import 'package:ofpay_mobile/services/auth_service.dart';
import 'package:ofpay_mobile/services/auto_sync_service.dart';
import 'package:ofpay_mobile/services/database.dart';
import 'package:ofpay_mobile/services/wallet_service.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

/// In-memory stand-in for [OfpayDatabase], enough to exercise the outbox and
/// refund rules without sqflite FFI.
class FakeDatabase implements OfpayDatabase {
  final Map<String, Map<String, dynamic>> outgoing = {};
  final Map<String, Map<String, dynamic>> incoming = {};
  final Map<String, String> meta = {};
  final Map<String, OfflineAllowance> allowances = {};
  int counter = 0;

  static const Set<String> _terminalFailureStates = {
    'REJECTED',
    'CONFLICT',
    'EXPIRED',
  };

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);

  @override
  Future<Map<String, dynamic>?> getDevice() async => null;

  @override
  Future<String?> getMeta(String key) async => meta[key];

  @override
  Future<void> setMeta(String key, String value) async {
    meta[key] = value;
  }

  @override
  Future<void> deleteMeta(String key) async {
    meta.remove(key);
  }

  @override
  Future<List<OfflineAllowance>> getAllowances() async {
    return allowances.values.toList();
  }

  @override
  Future<void> upsertAllowance(OfflineAllowance allowance) async {
    allowances[allowance.id] = allowance;
  }

  @override
  Future<int> incrementCounter() async {
    counter += 1;
    return counter;
  }

  @override
  Future<void> insertOutgoing({
    required String txId,
    required String qrB64,
    required String paymentJson,
    String batchId = '',
    int amountMinor = 0,
    String allowanceId = '',
  }) async {
    outgoing[txId] = {
      'tx_id': txId,
      'qr_b64': qrB64,
      'payment_json': paymentJson,
      'state': 'PENDING_SYNC',
      'created_at': DateTime.now().millisecondsSinceEpoch,
      'attempts': 0,
      'batch_id': batchId,
      'amount_minor': amountMinor,
      'allowance_id': allowanceId,
      'next_attempt_at': 0,
      'last_error': '',
    };
  }

  @override
  Future<Map<String, dynamic>?> getOutgoing(String txId) async {
    return outgoing[txId];
  }

  @override
  Future<void> updateOutgoingBatchId(String txId, String batchId) async {
    outgoing[txId]!['batch_id'] = batchId;
  }

  @override
  Future<List<Map<String, dynamic>>> getOutgoingPending({int? nowMs}) async {
    final now = nowMs ?? DateTime.now().millisecondsSinceEpoch;
    return outgoing.values.where((row) {
      if (row['state'] != 'PENDING_SYNC') return false;
      final next = (row['next_attempt_at'] as int?) ?? 0;
      return next == 0 || next <= now;
    }).toList();
  }

  @override
  Future<List<Map<String, dynamic>>> getOutgoingByState(String state) async {
    return outgoing.values.where((row) => row['state'] == state).toList();
  }

  @override
  Future<void> markOutgoingAttempt(
    String txId, {
    required String error,
    required int nextAttemptAtMs,
  }) async {
    final row = outgoing[txId]!;
    row['attempts'] = ((row['attempts'] as int?) ?? 0) + 1;
    row['last_error'] = error;
    row['next_attempt_at'] = nextAttemptAtMs;
  }

  @override
  Future<String?> transitionOutgoingState(
    String txId,
    String state, {
    bool refundSpend = false,
  }) async {
    final row = outgoing[txId];
    if (row == null) return null;
    final previous = row['state'] as String;
    if (previous == state) return null;
    row['state'] = state;
    row['next_attempt_at'] = 0;
    row['last_error'] = '';
    if (refundSpend && !_terminalFailureStates.contains(previous)) {
      final amount = (row['amount_minor'] as int?) ?? 0;
      final allowanceId = (row['allowance_id'] as String?) ?? '';
      final allowance = allowances[allowanceId];
      if (allowance != null && amount > 0) {
        final remaining = allowance.spentAmount.amount - amount;
        allowances[allowanceId] = allowance.copyWith(
          spentAmount: Pesewas(remaining < 0 ? 0 : remaining),
        );
      }
    }
    return previous;
  }

  @override
  Future<List<Map<String, dynamic>>> getIncomingPending() async {
    return incoming.values
        .where((row) => row['state'] == 'LOCALLY_VERIFIED')
        .toList();
  }

  @override
  Future<List<Map<String, dynamic>>> getIncomingInFlight() async {
    return incoming.values.where((row) {
      return row['state'] == 'LOCALLY_VERIFIED' ||
          row['state'] == 'REVIEW_REQUIRED';
    }).toList();
  }

  @override
  Future<String?> transitionIncomingState(String txId, String state) async {
    final row = incoming[txId];
    if (row == null) return null;
    final previous = row['state'] as String;
    if (previous == state) return null;
    row['state'] = state;
    return previous;
  }

  @override
  Future<void> clearUserData() async {
    outgoing.clear();
    incoming.clear();
    meta.clear();
    allowances.clear();
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  final uuidV4 = RegExp(
    r'^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$',
  );

  group('sync outcome interpretation (#7)', () {
    SyncItemOutcome interpret(
      String status, {
      String? code,
      String? reviewId,
    }) {
      final item = SyncItemResult(
        txId: 'tx_1',
        status: status,
        code: code,
        reviewId: reviewId,
      );
      final response = SyncResponse(batchId: 'batch_1', items: [item]);
      return interpretSyncResponse(response, 'tx_1');
    }

    test('maps accepted, review, rejected, duplicate and transient items', () {
      final accepted = interpret('BLOCKCHAIN_SUBMISSION');
      expect(accepted.state, 'BLOCKCHAIN_SUBMISSION');
      expect(accepted.prdState, PrdTransactionState.blockchainSubmission);
      expect(accepted.transient, isFalse);

      final review = interpret(
        'REVIEW_REQUIRED',
        code: 'CONFLICT',
        reviewId: 'review_1',
      );
      expect(review.state, 'REVIEW_REQUIRED');
      expect(review.prdState, PrdTransactionState.reviewRequired);
      expect(review.transient, isFalse);

      final rejected = interpret(
        'REJECTED',
        code: 'ALLOWANCE_EXHAUSTED',
      );
      expect(rejected.state, 'REJECTED');
      expect(rejected.prdState, PrdTransactionState.rejected);
      expect(rejected.transient, isFalse);

      final internal = interpret('REJECTED', code: 'INTERNAL');
      expect(internal.state, 'PENDING_SYNC');
      expect(internal.transient, isTrue);
      expect(internal.error, 'INTERNAL');

      final other = SyncItemResult(txId: 'tx_2', status: 'REJECTED');
      final otherResponse = SyncResponse(
        batchId: 'batch_1',
        items: [other],
      );
      final missing = interpretSyncResponse(otherResponse, 'tx_1');
      expect(missing.state, 'PENDING_SYNC');
      expect(missing.transient, isTrue);

      final duplicate = interpret('RECONCILED', code: 'DUPLICATE_TX');
      expect(duplicate.state, 'RECONCILED');
      expect(duplicate.prdState, PrdTransactionState.reconciled);
      expect(duplicate.transient, isFalse);
    });

    test('retry delay backs off exponentially and caps', () {
      expect(retryDelayMs(0), 1000);
      expect(retryDelayMs(1), 2000);
      expect(retryDelayMs(2), 4000);
      expect(retryDelayMs(6), 64000);
      expect(retryDelayMs(50), 64000);
      expect(isDueForRetry(0), isTrue);
      expect(isDueForRetry(null), isTrue);
      final now = DateTime.utc(2026, 12, 20, 12);
      final later = now.millisecondsSinceEpoch + 5000;
      final earlier = now.millisecondsSinceEpoch - 1;
      expect(isDueForRetry(later, now: now), isFalse);
      expect(isDueForRetry(earlier, now: now), isTrue);
    });

    test('maps server transaction states to PRD states', () {
      expect(prdStateFromStatus('RECONCILED'), PrdTransactionState.reconciled);
      expect(prdStateFromStatus('REJECTED'), PrdTransactionState.rejected);
      expect(prdStateFromStatus('CONFLICT'), PrdTransactionState.conflict);
      expect(prdStateFromStatus('EXPIRED'), PrdTransactionState.expired);
      final review = prdStateFromStatus('REVIEW_REQUIRED');
      expect(review, PrdTransactionState.reviewRequired);
      final submission = prdStateFromStatus('BLOCKCHAIN_SUBMISSION');
      expect(submission, PrdTransactionState.blockchainSubmission);
      expect(prdStateFromStatus('OTHER'), PrdTransactionState.pendingSync);
    });
  });

  group('idempotency headers (#7)', () {
    String iso(DateTime t) => t.toUtc().toIso8601String();

    test('reuses persisted batch id as Idempotency-Key on sync', () async {
      http.Request? captured;
      final client = MockClient((request) async {
        captured = request;
        return http.Response(
          jsonEncode({
            'data': {
              'batch_id': '11111111-1111-4111-8111-111111111111',
              'items': <Map<String, dynamic>>[],
            },
            'meta': {
              'request_id': 'req_1',
              'server_time': iso(DateTime.utc(2026, 12, 20, 12)),
            },
          }),
          200,
          headers: {'content-type': 'application/json'},
        );
      });
      final api = ApiClient(client: client, baseUrl: 'http://test.local');
      final service = WalletService(client: api);

      await service.syncTransactions(
        items: [
          {'tx_id': 'tx_1', 'qr_b64': 'qr_1'},
        ],
        batchId: '11111111-1111-4111-8111-111111111111',
      );

      expect(captured!.url.path, '/transactions/sync');
      expect(
        captured!.headers['Idempotency-Key'],
        '11111111-1111-4111-8111-111111111111',
      );
      final body = jsonDecode(captured!.body) as Map<String, dynamic>;
      expect(body['batch_id'], '11111111-1111-4111-8111-111111111111');
    });

    test('requestAllowance always sends an Idempotency-Key', () async {
      final headers = <String, String?>{};
      final now = DateTime.utc(2026, 12, 20, 12);
      final nowSeconds = now.millisecondsSinceEpoch ~/ 1000;
      final client = MockClient((request) async {
        headers['Idempotency-Key'] = request.headers['Idempotency-Key'];
        return http.Response(
          jsonEncode({
            'data': {
              'allowance_id': '22222222-2222-4222-8222-222222222222',
              'nonce': base64Encode(List<int>.filled(32, 7)),
              'max_amount_minor': 3000,
              'consumed_minor': 0,
              'mode': 'multi_spend',
              'not_before': nowSeconds - 300,
              'expires_at': nowSeconds + 7200,
              'signature_b64': base64Encode(List<int>.filled(64, 9)),
              'issuer_key_id': '0011223344556677',
            },
            'meta': {'request_id': 'req_1', 'server_time': iso(now)},
          }),
          200,
          headers: {'content-type': 'application/json'},
        );
      });
      final api = ApiClient(client: client, baseUrl: 'http://test.local');
      final service = WalletService(client: api);

      await service.requestAllowance(deviceId: 'dev_1', amountMinor: 1000);
      expect(headers['Idempotency-Key'], matches(uuidV4));

      await service.requestAllowance(
        deviceId: 'dev_1',
        amountMinor: 1000,
        idempotencyKey: '33333333-3333-4333-8333-333333333333',
      );
      expect(
        headers['Idempotency-Key'],
        '33333333-3333-4333-8333-333333333333',
      );
    });
  });

  group('recordOutgoingPayment honest sync (#7)', () {
    late DateTime serverNow;
    late FakeDatabase db;
    late WalletState state;
    late String syncStatus;
    late String? syncCode;
    late String? syncReviewId;
    late List<http.Request> syncRequests;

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

    PaymentQrPayload payloadFor(String txId) {
      return PaymentQrPayload(
        transactionId: txId,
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
    }

    setUp(() async {
      SharedPreferences.setMockInitialValues({});
      FlutterSecureStorage.setMockInitialValues({});
      serverNow = DateTime.utc(2026, 12, 20, 12);
      syncStatus = 'BLOCKCHAIN_SUBMISSION';
      syncCode = null;
      syncReviewId = null;
      syncRequests = [];
      db = FakeDatabase();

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
            syncRequests.add(request);
            final body = jsonDecode(request.body) as Map<String, dynamic>;
            final items = body['items'] as List<dynamic>;
            final item = items.first as Map<String, dynamic>;
            return ok({
              'batch_id': body['batch_id'],
              'items': [
                {
                  'tx_id': item['tx_id'],
                  'status': syncStatus,
                  if (syncCode != null) 'code': syncCode,
                  if (syncReviewId != null) 'review_id': syncReviewId,
                },
              ],
            });
          default:
            return http.Response('{}', 404);
        }
      });

      final api = ApiClient(client: client, baseUrl: 'http://test.local');
      final auth = AuthService(client: api, storage: TokenStorage());
      await auth.storage.init();
      state = WalletState(
        authService: auth,
        walletService: WalletService(client: api),
        database: db,
      );
      api.onServerTime = state.recordServerTime;
      await state.login(phoneE164: '+233200000001', password: 'secret');
    });

    test('accepted item uses persisted batch id and marks submitted', () async {
      await state.recordOutgoingPayment(payloadFor('tx_ok'), 'Recipient');

      final row = db.outgoing['tx_ok']!;
      expect(row['state'], 'BLOCKCHAIN_SUBMISSION');
      expect(row['batch_id'], matches(uuidV4));
      final captured = syncRequests.single;
      final body = jsonDecode(captured.body) as Map<String, dynamic>;
      expect(body['batch_id'], row['batch_id']);
      expect(captured.headers['Idempotency-Key'], row['batch_id']);
      final tx = state.transactions.single;
      expect(tx.prdState, PrdTransactionState.blockchainSubmission);
      expect(state.allowance.spentAmount, const Pesewas(500));
    });

    test('REVIEW_REQUIRED keeps spend and local state under review', () async {
      syncStatus = 'REVIEW_REQUIRED';
      syncCode = 'CONFLICT';
      syncReviewId = '55555555-5555-4555-8555-555555555555';

      await state.recordOutgoingPayment(payloadFor('tx_review'), 'Recipient');

      expect(db.outgoing['tx_review']!['state'], 'REVIEW_REQUIRED');
      final tx = state.transactions.single;
      expect(tx.prdState, PrdTransactionState.reviewRequired);
      expect(state.allowance.spentAmount, const Pesewas(500));
    });

    test('terminal rejection refunds reserved spend exactly once', () async {
      syncStatus = 'REVIEW_REQUIRED';
      syncCode = 'CONFLICT';
      await state.recordOutgoingPayment(payloadFor('tx_hold'), 'Recipient');
      expect(state.allowance.spentAmount, const Pesewas(500));

      // Later rejection releases the locally reserved spend once.
      final changed = await state.applyOutgoingOutcome('tx_hold', 'REJECTED');
      expect(changed, isTrue);
      expect(state.allowance.spentAmount, const Pesewas(400));
      final stored = db.allowances[state.allowance.id]!;
      expect(stored.spentAmount, const Pesewas(400));
      expect(state.transactions.single.prdState, PrdTransactionState.rejected);

      // Replaying the same outcome must not refund again.
      final again = await state.applyOutgoingOutcome('tx_hold', 'REJECTED');
      expect(again, isFalse);
      expect(state.allowance.spentAmount, const Pesewas(400));
      final storedAgain = db.allowances[state.allowance.id]!;
      expect(storedAgain.spentAmount, const Pesewas(400));
    });

    test('INTERNAL item failure stays pending with backoff metadata', () async {
      syncStatus = 'REJECTED';
      syncCode = 'INTERNAL';

      await state.recordOutgoingPayment(payloadFor('tx_internal'), 'Recipient');

      final row = db.outgoing['tx_internal']!;
      expect(row['state'], 'PENDING_SYNC');
      expect(row['attempts'], 1);
      expect(row['last_error'], 'INTERNAL');
      expect(row['next_attempt_at'] as int, greaterThan(0));
      final tx = state.transactions.single;
      expect(tx.prdState, PrdTransactionState.pendingSync);
      expect(state.allowance.spentAmount, const Pesewas(500));
      expect(state.error, contains('retry'));
    });

    test('definitive rejection on first sync refunds immediately', () async {
      syncStatus = 'REJECTED';
      syncCode = 'ALLOWANCE_EXHAUSTED';

      await state.recordOutgoingPayment(payloadFor('tx_reject'), 'Recipient');

      expect(db.outgoing['tx_reject']!['state'], 'REJECTED');
      expect(state.transactions.single.prdState, PrdTransactionState.rejected);
      expect(state.allowance.spentAmount, const Pesewas(400));
    });
  });

  group('AutoSyncService durable retries and honest chain polling (#7)', () {
    late FakeDatabase db;
    late List<http.Request> syncRequests;
    late int syncCalls;
    late String Function(int call) syncAction;
    late Map<String, Map<String, dynamic>> chainStates;
    late Set<String> chainOffline;

    String iso(DateTime t) => t.toUtc().toIso8601String();

    http.Response ok(Map<String, dynamic> data) {
      return http.Response(
        jsonEncode({
          'data': data,
          'meta': {
            'request_id': 'req_1',
            'server_time': iso(DateTime.utc(2026, 12, 20, 12)),
          },
        }),
        200,
        headers: {'content-type': 'application/json'},
      );
    }

    WalletService buildService() {
      final client = MockClient((request) async {
        if (request.url.path == '/transactions/sync') {
          syncCalls += 1;
          syncRequests.add(request);
          final action = syncAction(syncCalls);
          if (action == 'network') {
            throw const SocketException('offline');
          }
          final body = jsonDecode(request.body) as Map<String, dynamic>;
          final items = body['items'] as List<dynamic>;
          final item = items.first as Map<String, dynamic>;
          if (action == 'ok') {
            return ok({
              'batch_id': body['batch_id'],
              'items': [
                {
                  'tx_id': item['tx_id'],
                  'status': 'BLOCKCHAIN_SUBMISSION',
                  'chain_status': 'held',
                },
              ],
            });
          }
          if (action == 'internal') {
            return ok({
              'batch_id': body['batch_id'],
              'items': [
                {
                  'tx_id': item['tx_id'],
                  'status': 'REJECTED',
                  'code': 'INTERNAL',
                },
              ],
            });
          }
          return ok({
            'batch_id': body['batch_id'],
            'items': [
              {'tx_id': item['tx_id'], 'status': action},
            ],
          });
        }
        if (request.url.path.startsWith('/blockchain/transaction/')) {
          final txId = request.url.pathSegments.last;
          if (chainOffline.contains(txId)) {
            throw const SocketException('offline');
          }
          final entry = chainStates[txId];
          if (entry == null) {
            return http.Response('{}', 404);
          }
          return ok({
            'tx_id': txId,
            'state': entry['state'],
            'chain_status': entry['chain_status'] ?? 'confirmed',
            'blockchain_tx_hash': null,
            'block_number': null,
            'confirmed_at': null,
          });
        }
        return http.Response('{}', 404);
      });
      final api = ApiClient(client: client, baseUrl: 'http://test.local');
      return WalletService(client: api);
    }

    setUp(() {
      db = FakeDatabase();
      syncRequests = [];
      syncCalls = 0;
      syncAction = (_) => 'ok';
      chainStates = {};
      chainOffline = {};
    });

    test('persists a batch id and reuses it across retries', () async {
      db.outgoing['tx_1'] = {
        'tx_id': 'tx_1',
        'qr_b64': 'qr_1',
        'state': 'PENDING_SYNC',
        'attempts': 0,
        'batch_id': '',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      syncAction = (call) => call == 1 ? 'internal' : 'ok';
      final service = buildService();
      final walletState = WalletState(database: db, walletService: service);
      final sync = AutoSyncService(
        walletState: walletState,
        walletService: service,
        database: db,
      );

      await sync.retryNow();
      final batchId = db.outgoing['tx_1']!['batch_id'] as String;
      expect(batchId, matches(uuidV4));
      expect(db.outgoing['tx_1']!['state'], 'PENDING_SYNC');
      expect(db.outgoing['tx_1']!['attempts'], 1);
      expect(db.outgoing['tx_1']!['last_error'], 'INTERNAL');

      // Make the row due again and retry: the same key must be reused.
      db.outgoing['tx_1']!['next_attempt_at'] = 0;
      await sync.retryNow();
      expect(syncRequests, hasLength(2));
      final firstKey = syncRequests[0].headers['Idempotency-Key'];
      final secondKey = syncRequests[1].headers['Idempotency-Key'];
      expect(firstKey, batchId);
      expect(secondKey, batchId);
      expect(db.outgoing['tx_1']!['state'], 'BLOCKCHAIN_SUBMISSION');
    });

    test('network failure on one row does not stop the others', () async {
      db.outgoing['tx_fail'] = {
        'tx_id': 'tx_fail',
        'qr_b64': 'qr_fail',
        'state': 'PENDING_SYNC',
        'attempts': 0,
        'batch_id': 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      db.outgoing['tx_ok'] = {
        'tx_id': 'tx_ok',
        'qr_b64': 'qr_ok',
        'state': 'PENDING_SYNC',
        'attempts': 0,
        'batch_id': 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      syncAction = (call) => call == 1 ? 'network' : 'ok';
      final service = buildService();
      final walletState = WalletState(database: db, walletService: service);
      final sync = AutoSyncService(
        walletState: walletState,
        walletService: service,
        database: db,
      );

      await sync.retryNow();

      expect(db.outgoing['tx_fail']!['state'], 'PENDING_SYNC');
      expect(db.outgoing['tx_fail']!['attempts'], 1);
      expect(db.outgoing['tx_fail']!['last_error'], 'NETWORK');
      final retryAt = db.outgoing['tx_fail']!['next_attempt_at'] as int;
      expect(retryAt, greaterThan(0));
      expect(db.outgoing['tx_ok']!['state'], 'BLOCKCHAIN_SUBMISSION');
      expect(db.outgoing['tx_ok']!['attempts'], 0);
    });

    test('chain polling reconciles using transaction state', () async {
      db.outgoing['tx_review'] = {
        'tx_id': 'tx_review',
        'qr_b64': 'qr_review',
        'state': 'BLOCKCHAIN_SUBMISSION',
        'attempts': 0,
        'batch_id': 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      db.outgoing['tx_done'] = {
        'tx_id': 'tx_done',
        'qr_b64': 'qr_done',
        'state': 'BLOCKCHAIN_SUBMISSION',
        'attempts': 0,
        'batch_id': 'dddddddd-dddd-4ddd-8ddd-dddddddddddd',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      db.outgoing['tx_offline'] = {
        'tx_id': 'tx_offline',
        'qr_b64': 'qr_offline',
        'state': 'BLOCKCHAIN_SUBMISSION',
        'attempts': 0,
        'batch_id': 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',
        'amount_minor': 100,
        'allowance_id': 'a1',
        'next_attempt_at': 0,
        'last_error': '',
      };
      db.incoming['in_1'] = {
        'tx_id': 'in_1',
        'qr_b64': 'qr_in',
        'state': 'LOCALLY_VERIFIED',
      };
      chainStates = {
        'tx_review': {'state': 'REVIEW_REQUIRED', 'chain_status': 'review'},
        'tx_done': {'state': 'RECONCILED', 'chain_status': 'confirmed'},
        'in_1': {'state': 'RECONCILED', 'chain_status': 'confirmed'},
      };
      chainOffline = {'tx_offline'};

      final service = buildService();
      final walletState = WalletState(database: db, walletService: service);
      walletState.setTransactionsForTest([
        Transaction(
          id: 'tx_review',
          senderName: 'You',
          senderInitials: 'YO',
          recipientName: 'Recipient',
          recipientInitials: 'RE',
          amount: const Pesewas(100),
          isOutgoing: true,
          timestamp: DateTime.utc(2026, 12, 20, 12),
          prdState: PrdTransactionState.blockchainSubmission,
        ),
        Transaction(
          id: 'tx_done',
          senderName: 'You',
          senderInitials: 'YO',
          recipientName: 'Recipient',
          recipientInitials: 'RE',
          amount: const Pesewas(100),
          isOutgoing: true,
          timestamp: DateTime.utc(2026, 12, 20, 12),
          prdState: PrdTransactionState.blockchainSubmission,
        ),
        Transaction(
          id: 'in_1',
          senderName: 'Sender',
          senderInitials: 'SE',
          recipientName: 'You',
          recipientInitials: 'YO',
          amount: const Pesewas(100),
          isOutgoing: false,
          timestamp: DateTime.utc(2026, 12, 20, 12),
          prdState: PrdTransactionState.locallyVerified,
        ),
      ]);
      final sync = AutoSyncService(
        walletState: walletState,
        walletService: service,
        database: db,
      );

      await sync.retryNow();

      expect(db.outgoing['tx_review']!['state'], 'REVIEW_REQUIRED');
      expect(db.outgoing['tx_done']!['state'], 'RECONCILED');
      expect(db.outgoing['tx_offline']!['state'], 'BLOCKCHAIN_SUBMISSION');
      expect(db.incoming['in_1']!['state'], 'RECONCILED');
      final byId = {
        for (final tx in walletState.transactions) tx.id: tx.prdState,
      };
      expect(byId['tx_review'], PrdTransactionState.reviewRequired);
      expect(byId['tx_done'], PrdTransactionState.reconciled);
      expect(byId['in_1'], PrdTransactionState.reconciled);
    });
  });
}
