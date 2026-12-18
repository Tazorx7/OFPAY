// lib/services/auto_sync_service.dart
//
// Auto-sync (A8).
//
// Retries pending outgoing payments when connectivity returns, with
// jittered exponential backoff; refreshes the wallet on app resume;
// polls `BLOCKCHAIN_SUBMISSION → RECONCILED` via `GET
// /blockchain/transaction/{tx_id}`. Reuses `WalletService.syncTransactions`,
// which sends a fresh `Idempotency-Key` (batch_id) per call so retries are
// safe (see `docs/API.md` §3.4).
//
// Network reachability is inferred from the API client: a `NetworkException`
// means the device is offline and the cycle backs off rather than failing.

import 'dart:async';
import 'dart:math';

import 'package:flutter/material.dart';

import '../core/api_client.dart';
import '../models/api_models.dart';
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

  bool _running = false;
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
    _backoffMs = _initialBackoffMs;
    _scheduleRetry();
  }

  /// Stops the retry loop and poller.
  void stop() {
    _running = false;
    _pollTimer?.cancel();
    _pollTimer = null;
  }

  /// Runs an immediate sync cycle: retry pending outgoing payments, then
  /// reconcile in-flight transactions. Used on app resume and when
  /// connectivity is restored.
  Future<void> retryNow() async {
    _backoffMs = _initialBackoffMs;
    await _retryPendingOutgoing();
    await _reconcileInFlight();
    walletState.refresh();
  }

  /// Called by the app when the lifecycle resumes (app comes to foreground).
  Future<void> onResume() async {
    if (!_running) return;
    await Future.delayed(_refreshOnResumeDebounce);
    await retryNow();
  }

  /// One retry cycle: send pending outgoing payments, then poll chain status.
  Future<void> _scheduleRetry() async {
    if (!_running) return;
    await _retryPendingOutgoing();
    await _reconcileInFlight();
    if (!_running) return;
    // Jittered exponential backoff so multiple devices don't thundering-herd
    // the backend when connectivity returns at the same time.
    final jitter = Random().nextInt(_backoffMs ~/ 2);
    final delay = Duration(milliseconds: _backoffMs + jitter);
    _backoffMs = (_backoffMs * 2).clamp(_initialBackoffMs, _maxBackoffMs);
    _pollTimer = Timer(delay, _scheduleRetry);
  }

  /// Retries all outgoing payments still in `PENDING_SYNC`.
  ///
  /// A `NetworkException` means offline — leave the row as `PENDING_SYNC`
  /// and back off. A `409` from idempotent replay means the batch was already
  /// processed; advance the state to `BLOCKCHAIN_SUBMISSION`.
  Future<void> _retryPendingOutgoing() async {
    final pending = await database.getOutgoingPending();
    for (final row in pending) {
      if (!_running) break;
      final txId = row['tx_id'] as String;
      final qrB64 = row['qr_b64'] as String;
      try {
        await walletService.syncTransactions(
          items: [
            {'tx_id': txId, 'qr_b64': qrB64},
          ],
        );
        await database.updateOutgoingState(txId, 'BLOCKCHAIN_SUBMISSION');
      } on NetworkException {
        // Offline: keep PENDING_SYNC, retry next cycle.
      } on ApiException catch (e) {
        if (e.statusCode == 409) {
          // Idempotent replay: already accepted by the server.
          await database.updateOutgoingState(txId, 'BLOCKCHAIN_SUBMISSION');
        } else {
          rethrow;
        }
      }
    }
  }

  /// Polls chain status for transactions in `BLOCKCHAIN_SUBMISSION` until
  /// they reach `RECONCILED`, `REJECTED`, or `REVIEW_REQUIRED`.
  Future<void> _reconcileInFlight() async {
    if (_syncInFlight) return;
    _syncInFlight = true;
    try {
      final inFlight = await database.getOutgoingByState(
        'BLOCKCHAIN_SUBMISSION',
      );
      for (final row in inFlight) {
        if (!_running) break;
        final txId = row['tx_id'] as String;
        try {
          final status = await walletService.getChainStatus(txId);
          switch (status.chainStatus) {
            case 'RECONCILED':
              await database.updateOutgoingState(txId, 'RECONCILED');
              await _refreshTransactions();
              break;
            case 'REJECTED':
            case 'REVIEW_REQUIRED':
              await database.updateOutgoingState(txId, status.chainStatus);
              await _refreshTransactions();
              break;
            default:
              // Still BLOCKCHAIN_SUBMISSION or unknown: keep polling.
              break;
          }
        } on NetworkException {
          // Offline: keep BLOCKCHAIN_SUBMISSION, retry next cycle.
        } on ApiException {
          // Transient server error: keep polling.
        }
      }
    } finally {
      _syncInFlight = false;
    }
  }

  Future<void> _refreshTransactions() async {
    try {
      walletState.refresh();
    } catch (_) {
      // Non-fatal: the next poll cycle will try again.
    }
  }
}
