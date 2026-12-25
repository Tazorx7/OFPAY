import 'api_models.dart';
import 'transaction.dart';

/// Local handling decision for one item returned by `POST /transactions/sync`.
class SyncItemOutcome {
  /// Transaction state persisted on the outgoing row.
  final String state;
  final PrdTransactionState prdState;

  /// Server code (or local error) explaining the outcome.
  final String? error;

  /// True when the row should stay `PENDING_SYNC` and be retried later.
  final bool transient;

  const SyncItemOutcome({
    required this.state,
    required this.prdState,
    this.error,
    this.transient = false,
  });
}

/// Transaction states the server can return in sync items and chain status.
const Set<String> serverTransactionStates = {
  'BLOCKCHAIN_SUBMISSION',
  'REVIEW_REQUIRED',
  'REJECTED',
  'CONFLICT',
  'EXPIRED',
  'RECONCILED',
};

/// Codes that mean the server item failed for a transient reason even though
/// it was reported inside a 200 response.
const Set<String> transientSyncCodes = {
  'INTERNAL',
  'RATE_LIMITED',
  'BLOCKCHAIN_UNAVAILABLE',
};

/// Terminal rejection states whose locally reserved spend is refunded once.
const Set<String> terminalFailureStates = {
  'REJECTED',
  'CONFLICT',
  'EXPIRED',
};

bool isTerminalFailureState(String state) =>
    terminalFailureStates.contains(state);

/// Normalizes a server transaction state, or returns null for unknown values.
String? normalizeServerTransactionState(String? state) {
  final normalized = state?.trim().toUpperCase() ?? '';
  return serverTransactionStates.contains(normalized) ? normalized : null;
}

/// Interprets the per-item result for [txId] in [response].
///
/// Missing items, unknown states and transient server errors keep the local
/// row in `PENDING_SYNC` so the outbox can retry. Definitive outcomes are
/// mapped to the exact server state instead of assuming HTTP 200 meant success.
SyncItemOutcome interpretSyncResponse(SyncResponse response, String txId) {
  SyncItemResult? item;
  for (final candidate in response.items) {
    if (candidate.txId == txId) {
      item = candidate;
      break;
    }
  }
  if (item == null) {
    return const SyncItemOutcome(
      state: 'PENDING_SYNC',
      prdState: PrdTransactionState.pendingSync,
      error: 'SYNC_ITEM_MISSING',
      transient: true,
    );
  }
  final state = normalizeServerTransactionState(item.status);
  final code = item.code;
  if (state == null) {
    return SyncItemOutcome(
      state: 'PENDING_SYNC',
      prdState: PrdTransactionState.pendingSync,
      error: code ?? 'UNKNOWN_STATUS',
      transient: true,
    );
  }
  if (state == 'REJECTED' &&
      code != null &&
      transientSyncCodes.contains(code)) {
    return SyncItemOutcome(
      state: 'PENDING_SYNC',
      prdState: PrdTransactionState.pendingSync,
      error: code,
      transient: true,
    );
  }
  return SyncItemOutcome(
    state: state,
    prdState: prdStateFromStatus(state),
    error: code,
  );
}

/// Exponential retry delay for the [attempts]-th failed sync attempt.
int retryDelayMs(int attempts) {
  final exponent = attempts < 0 ? 0 : (attempts > 6 ? 6 : attempts);
  return 1000 * (1 << exponent);
}

/// Whether a persisted `next_attempt_at` timestamp is due at [now].
bool isDueForRetry(int? nextAttemptAtMs, {DateTime? now}) {
  if (nextAttemptAtMs == null || nextAttemptAtMs <= 0) return true;
  final nowMs = (now ?? DateTime.now()).millisecondsSinceEpoch;
  return nextAttemptAtMs <= nowMs;
}
