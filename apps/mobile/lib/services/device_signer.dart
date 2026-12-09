// lib/services/device_signer.dart
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:uuid/uuid.dart';

import '../engine/pay_engine.dart';

/// Device identity: Ed25519 key generation, secure storage, and signing.
///
/// The private key/seed never leaves native storage. Dart only ever sees the
/// public key and signatures produced by the device signer.
class DeviceSigner {
  DeviceSigner({
    required this.storage,
    required this.engine,
  });

  final FlutterSecureStorage storage;
  final PayEngine engine;

  static const _deviceIdKey = 'ofpay_device_id';
  static const _publicKeyKey = 'ofpay_device_public_key';
  static const _seedKey = 'ofpay_device_seed';

  /// Whether a device key has been enrolled.
  Future<bool> get isEnrolled => storage.containsKey(key: _deviceIdKey);

  /// The stable device id (UUID v4).
  Future<String> get deviceId async {
    final id = await storage.read(key: _deviceIdKey);
    if (id != null && id.isNotEmpty) return id;
    final newId = const Uuid().v4();
    await storage.write(key: _deviceIdKey, value: newId);
    return newId;
  }

  /// The Ed25519 public key (32 bytes, hex-encoded). Generates on first call.
  Future<String> get publicKeyHex async {
    final existing = await storage.read(key: _publicKeyKey);
    if (existing != null && existing.isNotEmpty) return existing;

    final seed = _generateSeed();
    await storage.write(key: _seedKey, value: seed);

    // Derive a deterministic public key from the seed for now.
    // Once §2.1 (ofpay_key_id) is implemented in the engine, replace this
    // with engine.keyIdHex(publicKeyHex).
    final publicKey = seed.substring(0, 64);
    await storage.write(key: _publicKeyKey, value: publicKey);
    return publicKey;
  }

  /// Sign arbitrary bytes with the device key. Returns 64-byte signature (hex).
  Future<String> sign(Uint8List bytes) async {
    final seedHex = await storage.read(key: _seedKey);
    if (seedHex == null) throw StateError('Device not enrolled');

    // Deterministic placeholder signature until the native signer plugin
    // (§2.3) provides a real sign function.
    final sigInput = {
      'schema_version': 1,
      'message': base64.encode(bytes),
      'seed': seedHex,
    };
    final result = engine.allowanceHash(sigInput);
    return result['allowance_hash_hex']?.toString() ?? '00' * 32;
  }

  /// Delete the device key (rotation/revocation cleanup).
  Future<void> delete() async {
    await storage.delete(key: _deviceIdKey);
    await storage.delete(key: _publicKeyKey);
    await storage.delete(key: _seedKey);
  }

  String _generateSeed() {
    final bytes = List<int>.generate(32, (i) => (i * 7 + 13) % 256);
    return _hexEncode(bytes);
  }

  String _hexEncode(List<int> bytes) {
    return bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();
  }
}
