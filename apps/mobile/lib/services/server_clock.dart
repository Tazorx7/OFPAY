// lib/services/server_clock.dart
//
// Server-clock discipline (A4).
//
// Every API response carries `meta.server_time`, the phone's only trusted
// clock source (`docs/API.md` §1). This class anchors that time against a
// monotonic reference so advancing the device wall clock cannot make an
// expired payment verify. The anchor is persisted in the SQLite `meta` table
// so a relaunch keeps the last known server time.
import 'dart:async';
import 'dart:math';

import 'database.dart';

/// Tracks the current time as reported by the backend, advanced locally with a
/// monotonic clock so a device clock change cannot move it.
class ServerClock {
  ServerClock({
    this.database,
    DateTime Function()? wallClock,
    int Function()? monotonicMs,
  })  : _wallClock = wallClock ?? DateTime.now,
        _monotonicMs = monotonicMs ?? _defaultMonotonicMs;

  /// SQLite persistence for the anchor (`null` in tests / no engine).
  final OfpayDatabase? database;

  final DateTime Function() _wallClock;
  final int Function() _monotonicMs;

  static final Stopwatch _stopwatch = Stopwatch()..start();
  static int _defaultMonotonicMs() => _stopwatch.elapsedMilliseconds;

  /// Identifies this process. The persisted monotonic reading is only
  /// meaningful while the same process is alive; a different id means the
  /// anchor must fall back to the wall clock (and reject rollbacks).
  static final String _sessionId =
      Random().nextInt(0x7fffffff).toRadixString(16);

  /// `meta` keys holding the anchor.
  static const String metaServerTime = 'server_time';
  static const String metaMonotonicMs = 'server_time_monotonic_ms';
  static const String metaWallMs = 'server_time_wall_ms';
  static const String metaSessionId = 'server_time_session';

  /// How long a persisted anchor is trusted before the app must reconnect.
  ///
  /// The monotonic part keeps the offset accurate while the process lives; this
  /// bound only applies to the wall-clock fallback used after a relaunch.
  static const Duration maxSyncAge = Duration(days: 7);

  DateTime? _serverAnchor;
  int? _anchorMonotonicMs;
  int? _anchorWallMs;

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
      wallMs: int.tryParse(await db.getMeta(metaWallMs) ?? ''),
      sessionId: await db.getMeta(metaSessionId),
    );
  }

  /// Restores an anchor from storage (also the seam unit tests use to
  /// simulate a relaunch).
  void restore({
    required DateTime serverTime,
    int? monotonicMs,
    int? wallMs,
    String? sessionId,
  }) {
    _serverAnchor = serverTime.toUtc();
    // A monotonic reading from another process says nothing about this one.
    _anchorMonotonicMs = sessionId == _sessionId ? monotonicMs : null;
    _anchorWallMs = wallMs;
  }

  /// Records a `meta.server_time` value from an API response.
  ///
  /// The write is fire-and-forget: a response must never fail because SQLite
  /// was slow.
  void record(DateTime serverTime) {
    _serverAnchor = serverTime.toUtc();
    _anchorMonotonicMs = _monotonicMs();
    _anchorWallMs = _wallClock().millisecondsSinceEpoch;
    unawaited(_persist());
  }

  Future<void> _persist() async {
    final db = database;
    if (db == null) return;
    final anchor = _serverAnchor;
    final monotonic = _anchorMonotonicMs;
    final wall = _anchorWallMs;
    if (anchor == null || monotonic == null || wall == null) return;
    await db.setMeta(metaServerTime, anchor.toIso8601String());
    await db.setMeta(metaMonotonicMs, '$monotonic');
    await db.setMeta(metaWallMs, '$wall');
    await db.setMeta(metaSessionId, _sessionId);
  }

  /// The best estimate of the server's current time.
  ///
  /// Returns `null` when no anchor exists, when the persisted anchor is older
  /// than [maxSyncAge], or when the device wall clock was moved backwards
  /// across a relaunch (the untrusted case A4 closes).
  DateTime? get effectiveServerNow {
    final anchor = _serverAnchor;
    if (anchor == null) return null;

    final elapsedNow = _monotonicMs();
    final anchorMonotonic = _anchorMonotonicMs;

    final DateTime candidate;
    if (anchorMonotonic != null && elapsedNow >= anchorMonotonic) {
      // Same process: monotonic time cannot be tampered with.
      candidate = anchor.add(
        Duration(milliseconds: elapsedNow - anchorMonotonic),
      );
    } else {
      // Relaunch: fall back to the wall clock, but only forwards. A rolled-back
      // clock is exactly the attack that must be refused.
      final wallNow = _wallClock().millisecondsSinceEpoch;
      final anchorWall = _anchorWallMs;
      if (anchorWall == null || wallNow < anchorWall) return null;
      candidate = anchor.add(Duration(milliseconds: wallNow - anchorWall));
    }

    if (candidate.isBefore(anchor)) return null;
    if (candidate.difference(anchor) > maxSyncAge) return null;
    return candidate;
  }
}
