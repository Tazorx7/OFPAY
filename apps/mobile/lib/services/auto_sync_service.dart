// lib/services/auto_sync_service.dart
//
// Auto-sync (A8, #7).
//
// Retries pending outgoing payments when connectivity returns, with
// jittered exponential backoff; refreshes the wallet on app resume;
// polls `GET /blockchain/transaction/{tx_id}` until the server reports a
// settled transaction state. Each outgoing row keeps a stable `batch_id` that
// is reused as the `Idempotency-Key`, so retries are safe across process
// restarts (see `docs/API.md` §3.4).
//
// Network reachability is inferred from the API client: a `NetworkException`
// means the device is offline and the row backs off rather than failing.
// One item failing never aborts the cycle or stops the retry timer.

import 'dart:async';
import 'dart:math';

import 'package:uuid/uuid.dart';

import '../core/api_client.dart';
import '../models/sync_outcome.dart';
import '../services/database.dart';
import '../services/wallet_service.dart';
import '../state/wallet_state.dart';

/// Background sync driver for outgoing payments.
///
/// Call [start] once the app is initialized and [retryNow] when the app
/// resumes or connectivity is restored. Call [stop] when the app is destroyed.
class AutoSyncService {
  AutoSyncService({
    required this.walletState,
    required this.walletService,
    required this.database,
  });

  final WalletState walletState;
  final WalletService walletService;
  final OfpayDatabase database;

  final Uuid _uuid = const Uuid();

  bool _running = false;
  bool _stopped = false;
  Timer? _pollTimer;
  int _backoffMs = _initialBackoffMs;

  static const int _initialBackoffMs = 1000;
  static const int _maxBackoffMs = 30000;
  static const Duration _refreshOnResumeDebounce = Duration(seconds: 2);

  /// Whether a sync cycle is currently in flight.
  bool get isSyncing => _syncInFlight;
  bool _syncInFlight = false;

  /// Starts the retry loop and the chain-status poller. Safe to call once.
  void start() {
    if (_running) return;
    _running = true;
    _stopped = false;
    _backoffMs = _initialBackoffMs;
    _scheduleRetry();
  }

  /// Stops the retry loop and poller.
  void stop() {
    _running = false;
    _stopped = true;
    _pollTimer?.cancel();
    _pollTimer = null;
  }

  /// Runs an immediate sync cycle: retry pending outgoing payments, then
  /// reconcile in-flight transactions. Used on app resume and when
  /// connectivity is restored.
  Future<void> retryNow() async {
    _backoffMs = _initialBackoffMs;
    await _runCycle(refresh: true);
  }

  /// Called by the app when the lifecycle resumes (app comes to foreground).
  Future<void> onResume() async {
    if (!_running) return;
    await Future.delayed(_refreshOnResumeDebounce);
    await retryNow();
  }

  /// One sync cycle followed by a refresh; never lets failures escape so the
  /// retry timer keeps running.
  Future<void> _runCycle({bool refresh = false}) async {
    var changed = false;
    try {
      await _retryPendingOutgoing();
      changed = await _reconcileInFlight();
    } catch (_) {
      // A failed listing/cycle must not kill the retry loop.
    }
    if (!refresh && !changed) return;
    try {
      await walletState.refresh();
    } catch (_) {
      // Non-fatal: the next cycle will try again.
    }
  }

  /// One retry cycle: send pending outgoing payments, then poll chain status.
  Future<void> _scheduleRetry() async {
    if (!_running) return;
    await _runCycle();
    if (!_running || _stopped) return;
    // Jittered exponential backoff so multiple devices don't thundering-herd
    // the backend when connectivity returns at the same time.
    final jitter = Random().nextInt(_backoffMs ~/ 2);
    final delay = Duration(milliseconds: _backoffMs + jitter);
    _backoffMs = (_backoffMs * 2).clamp(_initialBackoffMs, _maxBackoffMs);
    _pollTimer = Timer(delay, _scheduleRetry);
  }

  /// Retries all outgoing payments still in `PENDING_SYNC` that are due.
  Future<void> _retryPendingOutgoing() async {
    final pending = await database.getOutgoingPending(
      nowMs: DateTime.now().millisecondsSinceEpoch,
    );
    for (final row in pending) {
      if (_stopped) break;
      await _syncRow(row);
    }
  }

  /// Sends one outgoing row using its persisted batch id / idempotency key.
  Future<void> _syncRow(Map<String, dynamic> row) async {
    final txId = row['tx_id'] as String;
    final qrB64 = row['qr_b64'] as String;
    final attempts = (row['attempts'] as int?) ?? 0;
    try {
      var batchId = (row['batch_id'] as String?) ?? '';
      if (batchId.isEmpty) {
        batchId = _uuid.v4();
        await database.updateOutgoingBatchId(txId, batchId);
      }
      final response = await walletService.syncTransactions(
        items: [
          {'tx_id': txId, 'qr_b64': qrB64},
        ],
        batchId: batchId,
      );
      final outcome = interpretSyncResponse(response, txId);
      if (outcome.transient) {
        await _scheduleRetryFor(txId, attempts, outcome.error ?? 'TRANSIENT');
        return;
      }
      await walletState.applyOutgoingOutcome(txId, outcome.state);
    } on NetworkException {
      await _scheduleRetryFor(txId, attempts, 'NETWORK');
    } on ApiException catch (e) {
      // Includes 409 idempotency conflicts and transient 5xx: keep the row
      // durable with backoff instead of assuming the server accepted it.
      await _scheduleRetryFor(
        txId,
        attempts,
        e.code.isNotEmpty ? e.code : 'HTTP_${e.statusCode}',
      );
    } catch (_) {
      await _scheduleRetryFor(txId, attempts, 'SYNC_ERROR');
    }
  }

  Future<void> _scheduleRetryFor(
    String txId,
    int attempts,
    String error,
  ) async {
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final nextAttemptAt = nowMs + retryDelayMs(attempts);
    try {
      await database.markOutgoingAttempt(
        txId,
        error: error,
        nextAttemptAtMs: nextAttemptAt,
      );
    } catch (_) {
      // Best-effort bookkeeping; the row remains PENDING_SYNC.
    }
  }

  /// Polls chain status for in-flight transactions until the server reports a
  /// settled transaction state, and reconciles locally accepted incoming
  /// payments once their chain transaction confirms or fails.
  ///
  /// Returns whether any local row changed state.
  Future<bool> _reconcileInFlight() async {
    if (_syncInFlight) return false;
    _syncInFlight = true;
    var changed = false;
    try {
      final inFlight = <Map<String, dynamic>>[
        ...await database.getOutgoingByState('BLOCKCHAIN_SUBMISSION'),
        ...await database.getOutgoingByState('REVIEW_REQUIRED'),
      ];
      for (final row in inFlight) {
        if (_stopped) break;
        final txId = row['tx_id'] as String;
        try {
          final status = await walletService.getChainStatus(txId);
          final state = normalizeServerTransactionState(status.state);
          if (state == null ||
              state == 'BLOCKCHAIN_SUBMISSION' ||
              state == 'PENDING_SYNC') {
            continue;
          }
          changed =
              await walletState.applyOutgoingOutcome(txId, state) || changed;
        } on NetworkException {
          // Offline: keep state, retry next cycle.
        } on ApiException {
          // Transient server error: keep polling.
        } catch (_) {
          // Isolate per-row failures.
        }
      }

      final incoming = await database.getIncomingInFlight();
      for (final row in incoming) {
        if (_stopped) break;
        final txId = row['tx_id'] as String;
        try {
          final status = await walletService.getChainStatus(txId);
          final state = normalizeServerTransactionState(status.state);
          if (state == null ||
              state == 'BLOCKCHAIN_SUBMISSION' ||
              state == 'PENDING_SYNC') {
            continue;
          }
          changed =
              await walletState.applyIncomingOutcome(txId, state) || changed;
        } on NetworkException {
          // Offline: keep LOCAL_VERIFIED, retry next cycle.
        } on ApiException {
          // Not yet synced by the sender (e.g. 404): keep LOCAL_VERIFIED.
        } catch (_) {
          // Isolate per-row failures.
        }
      }
    } catch (_) {
      // Listing failure must not kill the retry loop.
    } finally {
      _syncInFlight = false;
    }
    return changed;
  }
}
