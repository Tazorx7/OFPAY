// lib/services/server_clock.dart
//
// Server-clock discipline (A4).
//
// Every API response carries `meta.server_time`, the phone's only trusted
// clock source (`docs/API.md` §1). This class anchors that time against a
// monotonic reference so advancing the device wall clock cannot make an
// expired payment verify. The anchor is persisted in the SQLite `meta` table
// for diagnostics, but `meta.server_time` must be refreshed after a relaunch:
// the wall clock is never trusted to advance the anchor across processes.
import 'dart:async';
import 'dart:math';

import 'database.dart';

/// Tracks the current time as reported by the backend, advanced locally with a
/// monotonic clock so a device clock change cannot move it.
class ServerClock {
  ServerClock({this.database, int Function()? monotonicMs})
      : _monotonicMs = monotonicMs ?? _defaultMonotonicMs;

  /// SQLite persistence for the anchor (`null` in tests / no engine).
  final OfpayDatabase? database;

  final int Function() _monotonicMs;

  static final Stopwatch _stopwatch = Stopwatch()..start();
  static int _defaultMonotonicMs() => _stopwatch.elapsedMilliseconds;

  /// Identifies this process. The persisted monotonic reading is only
  /// meaningful while the same process is alive; a different id means the
  /// anchor cannot be trusted and a fresh `meta.server_time` is required.
  static final String _sessionId =
      Random().nextInt(0x7fffffff).toRadixString(16);

  /// `meta` keys holding the anchor.
  static const String metaServerTime = 'server_time';
  static const String metaMonotonicMs = 'server_time_monotonic_ms';
  static const String metaSessionId = 'server_time_session';

  /// How long an in-process anchor may run before the app must reconnect.
  static const Duration maxSyncAge = Duration(days: 7);

  DateTime? _serverAnchor;
  int? _anchorMonotonicMs;

  /// Whether a server-time anchor is available at all.
  bool get isSynced => _serverAnchor != null;

  /// Loads the persisted anchor, if any. Safe to call more than once.
  Future<void> load() async {
    if (_serverAnchor != null) return;
    final db = database;
    if (db == null) return;
    final rawServer = await db.getMeta(metaServerTime);
    final anchor = rawServer == null ? null : DateTime.tryParse(rawServer);
    if (anchor == null) return;
    restore(
      serverTime: anchor,
      monotonicMs: int.tryParse(await db.getMeta(metaMonotonicMs) ?? ''),
      sessionId: await db.getMeta(metaSessionId),
    );
  }

  /// Restores an anchor from storage (also the seam unit tests use to
  /// simulate a relaunch). An anchor from another process is discarded because
  /// the device wall clock cannot prove how much time has elapsed since it was
  /// recorded.
  void restore({
    required DateTime serverTime,
    int? monotonicMs,
    String? sessionId,
  }) {
    if (sessionId != _sessionId || monotonicMs == null) {
      _serverAnchor = null;
      _anchorMonotonicMs = null;
      return;
    }
    _serverAnchor = serverTime.toUtc();
    _anchorMonotonicMs = monotonicMs;
  }

  /// Records a `meta.server_time` value from an API response.
  ///
  /// The write is fire-and-forget: a response must never fail because SQLite
  /// was slow.
  void record(DateTime serverTime) {
    _serverAnchor = serverTime.toUtc();
    _anchorMonotonicMs = _monotonicMs();
    unawaited(_persist());
  }

  Future<void> _persist() async {
    final db = database;
    if (db == null) return;
    final anchor = _serverAnchor;
    final monotonic = _anchorMonotonicMs;
    if (anchor == null || monotonic == null) return;
    await db.setMeta(metaServerTime, anchor.toIso8601String());
    await db.setMeta(metaMonotonicMs, '$monotonic');
    await db.setMeta(metaSessionId, _sessionId);
  }

  /// The best estimate of the server's current time.
  ///
  /// Returns `null` when no in-process anchor exists, when the persisted anchor
  /// came from a previous process, when the anchor is older than [maxSyncAge],
  /// or when the monotonic reference moved backwards. Callers must reconnect
  /// for a fresh `meta.server_time` instead of using the device wall clock.
  DateTime? get effectiveServerNow {
    final anchor = _serverAnchor;
    final anchorMonotonic = _anchorMonotonicMs;
    if (anchor == null || anchorMonotonic == null) return null;

    final elapsedNow = _monotonicMs();
    if (elapsedNow < anchorMonotonic) return null;
    final candidate = anchor.add(
      Duration(milliseconds: elapsedNow - anchorMonotonic),
    );
    if (candidate.difference(anchor) > maxSyncAge) return null;
    return candidate;
  }
}
