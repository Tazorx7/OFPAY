// lib/services/database.dart
import 'package:sqflite/sqflite.dart';
import 'package:path/path.dart';

import '../core/currency.dart';
import '../models/allowance.dart';

/// Local SQLite database: allowances, pending sends, incoming payments,
/// device counters, and server clock.
class OfpayDatabase {
  OfpayDatabase._internal(this._db);

  static OfpayDatabase? _instance;

  final Database _db;

  factory OfpayDatabase() {
    if (_instance == null) {
      throw StateError(
        'OfpayDatabase not initialized. Call OfpayDatabase.open() first.',
      );
    }
    return _instance!;
  }

  static Future<OfpayDatabase> open() async {
    final dbPath = await getDatabasesPath();
    final path = join(dbPath, 'ofpay.db');
    final db = await openDatabase(
      path,
      version: 2,
      onCreate: _onCreate,
      onUpgrade: _onUpgrade,
    );
    _instance = OfpayDatabase._internal(db);
    return _instance!;
  }

  static Future<void> _onCreate(Database db, int version) async {
    await db.execute('''
      CREATE TABLE IF NOT EXISTS device (
        device_id TEXT PRIMARY KEY,
        key_alias TEXT,
        key_id TEXT,
        counter INTEGER NOT NULL DEFAULT 0,
        enrolled_at INTEGER NOT NULL
      )
    ''');
    await db.execute('''
      CREATE TABLE IF NOT EXISTS allowances (
        allowance_id TEXT PRIMARY KEY,
        nonce TEXT NOT NULL DEFAULT '',
        max_amount_minor INTEGER NOT NULL,
        mode TEXT NOT NULL,
        not_before INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        signature_b64 TEXT NOT NULL DEFAULT '',
        issuer_key_id TEXT NOT NULL DEFAULT '',
        consumed_minor INTEGER NOT NULL DEFAULT 0,
        device_id TEXT NOT NULL DEFAULT '',
        created_at INTEGER NOT NULL
      )
    ''');
    await db.execute('''
      CREATE TABLE IF NOT EXISTS outgoing (
        tx_id TEXT PRIMARY KEY,
        qr_b64 TEXT NOT NULL,
        payment_json TEXT NOT NULL,
        state TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0
      )
    ''');
    await db.execute('''
      CREATE TABLE IF NOT EXISTS incoming (
        tx_id TEXT PRIMARY KEY,
        qr_b64 TEXT NOT NULL,
        amount_minor INTEGER NOT NULL,
        sender_wallet_id TEXT NOT NULL,
        sender_device_id TEXT NOT NULL,
        sender_name TEXT NOT NULL,
        state TEXT NOT NULL,
        seen_at INTEGER NOT NULL
      )
    ''');
    await db.execute('''
      CREATE TABLE IF NOT EXISTS meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      )
    ''');
  }

  static Future<void> _onUpgrade(
      Database db, int oldVersion, int newVersion) async {
    if (oldVersion < 2) {
      // Persist which device holds each allowance so it survives restarts.
      await db.execute(
          "ALTER TABLE allowances ADD COLUMN device_id TEXT NOT NULL DEFAULT ''");
    }
  }

  // ------------------------------------------------------------------
  // Device
  // ------------------------------------------------------------------
  Future<Map<String, dynamic>?> getDevice() async {
    final rows = await _db.query('device', limit: 1);
    if (rows.isEmpty) return null;
    return rows.first;
  }

  Future<void> upsertDevice({
    required String deviceId,
    required String keyAlias,
    required String keyId,
    required int counter,
  }) async {
    // Re-enrolment must not reset the monotonic counter: a payment signed with
    // a reused counter would be rejected (or worse, replay-conflicted).
    await _db.insert(
        'device',
        {
          'device_id': deviceId,
          'key_alias': keyAlias,
          'key_id': keyId,
          'counter': counter,
          'enrolled_at': DateTime.now().millisecondsSinceEpoch,
        },
        conflictAlgorithm: ConflictAlgorithm.ignore);
    await _db.update(
      'device',
      {'key_alias': keyAlias, 'key_id': keyId},
      where: 'device_id = ?',
      whereArgs: [deviceId],
    );
  }

  Future<int> incrementCounter() async {
    return _db.transaction((txn) async {
      final updated =
          await txn.rawUpdate('UPDATE device SET counter = counter + 1');
      if (updated == 0) {
        throw StateError('No enrolled device; cannot allocate a counter');
      }
      final rows = await txn.query('device', columns: ['counter'], limit: 1);
      return rows.first['counter'] as int;
    });
  }

  // ------------------------------------------------------------------
  // Allowances
  // ------------------------------------------------------------------
  Future<List<OfflineAllowance>> getAllowances() async {
    final rows = await _db.query('allowances', orderBy: 'created_at DESC');
    return rows.map((r) => _allowanceFromRow(r)).toList();
  }

  Future<void> upsertAllowance(OfflineAllowance allowance) async {
    await _db.insert(
        'allowances',
        {
          'allowance_id': allowance.id,
          'nonce': allowance.nonceB64,
          'max_amount_minor': allowance.maxAmount.amount,
          'mode': allowance.mode,
          'not_before': allowance.notBefore,
          'expires_at': allowance.expiresAtSeconds,
          'signature_b64': allowance.signatureB64,
          'issuer_key_id': allowance.issuerKeyId,
          'consumed_minor': allowance.spentAmount.amount,
          'device_id': allowance.deviceId,
          'created_at': DateTime.now().millisecondsSinceEpoch,
        },
        conflictAlgorithm: ConflictAlgorithm.replace);
  }

  Future<void> deleteAllowance(String allowanceId) async {
    await _db.delete(
      'allowances',
      where: 'allowance_id = ?',
      whereArgs: [allowanceId],
    );
  }

  OfflineAllowance _allowanceFromRow(Map<String, dynamic> r) {
    return OfflineAllowance(
      id: r['allowance_id'] as String,
      maxAmount: Pesewas(r['max_amount_minor'] as int),
      spentAmount: Pesewas(r['consumed_minor'] as int),
      expiry: DateTime.fromMillisecondsSinceEpoch(
        (r['expires_at'] as int) * 1000,
      ),
      deviceId: (r['device_id'] as String?) ?? '',
      nonceB64: (r['nonce'] as String?) ?? '',
      signatureB64: (r['signature_b64'] as String?) ?? '',
      issuerKeyId: (r['issuer_key_id'] as String?) ?? '',
      notBefore: (r['not_before'] as int?) ?? 0,
      mode: (r['mode'] as String?) ?? 'multi_spend',
    );
  }

  // ------------------------------------------------------------------
  // Outgoing payments
  // ------------------------------------------------------------------
  Future<List<Map<String, dynamic>>> getOutgoingPending() async {
    return await _db.query(
      'outgoing',
      where: 'state = ?',
      whereArgs: ['PENDING_SYNC'],
    );
  }

  Future<List<Map<String, dynamic>>> getOutgoingByState(String state) async {
    return await _db.query('outgoing', where: 'state = ?', whereArgs: [state]);
  }

  Future<void> insertOutgoing({
    required String txId,
    required String qrB64,
    required String paymentJson,
  }) async {
    await _db.insert(
        'outgoing',
        {
          'tx_id': txId,
          'qr_b64': qrB64,
          'payment_json': paymentJson,
          'state': 'PENDING_SYNC',
          'created_at': DateTime.now().millisecondsSinceEpoch,
          'attempts': 0,
        },
        conflictAlgorithm: ConflictAlgorithm.replace);
  }

  Future<void> updateOutgoingState(String txId, String state) async {
    await _db.update(
      'outgoing',
      {'state': state},
      where: 'tx_id = ?',
      whereArgs: [txId],
    );
  }

  // ------------------------------------------------------------------
  // Incoming payments
  // ------------------------------------------------------------------
  Future<List<Map<String, dynamic>>> getIncomingPending() async {
    return await _db.query(
      'incoming',
      where: 'state = ?',
      whereArgs: ['LOCALLY_VERIFIED'],
    );
  }

  Future<bool> hasIncoming(String txId) async {
    final rows = await _db.query(
      'incoming',
      columns: ['tx_id'],
      where: 'tx_id = ?',
      whereArgs: [txId],
      limit: 1,
    );
    return rows.isNotEmpty;
  }

  /// Stores an incoming payment once. Returns false when the tx was already
  /// accepted and recorded.
  Future<bool> insertIncoming({
    required String txId,
    required String qrB64,
    required int amountMinor,
    required String senderWalletId,
    required String senderDeviceId,
    required String senderName,
  }) async {
    final rowId = await _db.insert(
        'incoming',
        {
          'tx_id': txId,
          'qr_b64': qrB64,
          'amount_minor': amountMinor,
          'sender_wallet_id': senderWalletId,
          'sender_device_id': senderDeviceId,
          'sender_name': senderName,
          'state': 'LOCALLY_VERIFIED',
          'seen_at': DateTime.now().millisecondsSinceEpoch,
        },
        conflictAlgorithm: ConflictAlgorithm.ignore);
    return rowId != 0;
  }

  // ------------------------------------------------------------------
  // Meta (server clock, chain context)
  // ------------------------------------------------------------------
  Future<String?> getMeta(String key) async {
    final rows = await _db.query('meta', where: 'key = ?', whereArgs: [key]);
    if (rows.isEmpty) return null;
    return rows.first['value'] as String?;
  }

  Future<void> setMeta(String key, String value) async {
    await _db.insert(
        'meta',
        {
          'key': key,
          'value': value,
        },
        conflictAlgorithm: ConflictAlgorithm.replace);
  }

  /// Deletes all locally persisted wallet data (logout / device reset).
  Future<void> clearUserData() async {
    await _db.transaction((txn) async {
      await txn.delete('allowances');
      await txn.delete('outgoing');
      await txn.delete('incoming');
      await txn.delete('device');
      await txn.delete('meta');
    });
  }

  Future<void> close() async {
    await _db.close();
  }
}
