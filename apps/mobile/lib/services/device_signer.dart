// lib/services/device_signer.dart

import 'dart:typed_data';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:uuid/uuid.dart';

import '../core/ed25519.dart';
import '../core/encoding.dart';

/// Device identity: secure storage for the device id/key material plus the
/// signing seam used by enrolment, payments and wallet cards.
///
/// The 32-byte Ed25519 seed lives only in secure storage and is never passed
/// over the FFI boundary; callers only ever see the 32-byte public key and
/// 64-byte signatures. The primitive itself lives in `core/ed25519.dart`.
///
/// Call sites are already correct: they hand over the exact bytes produced by
/// `ofpay_challenge_signing_bytes` / `ofpay_payment_signing_bytes` /
/// `ofpay_wallet_id_signing_bytes` and get a 64-byte signature back.
class DeviceSigner {
  DeviceSigner({required this.storage});

  final FlutterSecureStorage storage;

  static const _deviceIdKey = 'ofpay_device_id';
  static const _publicKeyKey = 'ofpay_device_public_key';
  static const _keyIdKey = 'ofpay_device_key_id';
  static const _seedKey = 'ofpay_device_seed';

  /// Whether this device has been enrolled with the backend.
  Future<bool> get isEnrolled => storage.containsKey(key: _keyIdKey);

  /// The 8-byte `key_id` hex recorded at enrolment, if any.
  Future<String?> get enrolledKeyId => storage.read(key: _keyIdKey);

  /// Records a successful enrolment.
  Future<void> markEnrolled(String keyIdHex) async {
    await storage.write(key: _keyIdKey, value: keyIdHex);
  }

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
    final seed = await _seed();
    final derived = bytesToHex(await ed25519PublicKeyFromSeed(seed));
    await storage.write(key: _publicKeyKey, value: derived);
    return derived;
  }

  /// The stored Ed25519 public key, or null when no key exists yet. Never
  /// generates or replaces key material.
  Future<String?> readPublicKeyHex() => storage.read(key: _publicKeyKey);

  /// Sign arbitrary bytes with the device key. Returns a 64-byte signature
  /// (hex), which is what `ofpay_*_signature_hex` fields expect.
  Future<String> sign(Uint8List bytes) async {
    final seed = await _seed();
    return bytesToHex(await ed25519Sign(seed: seed, message: bytes));
  }

  /// Delete the device key material (rotation/revocation cleanup).
  Future<void> delete() async {
    await storage.delete(key: _deviceIdKey);
    await storage.delete(key: _publicKeyKey);
    await storage.delete(key: _keyIdKey);
    await storage.delete(key: _seedKey);
  }

  /// The device seed (32 bytes), created on first use.
  Future<Uint8List> _seed() async {
    final existing = await storage.read(key: _seedKey);
    if (existing != null && existing.isNotEmpty) {
      final seed = hexToBytes(existing);
      if (seed.length == ed25519SeedBytes) return seed;
      // Stored material of the wrong length cannot be a valid Ed25519 seed;
      // treat it as missing rather than signing with something derived from it.
      await storage.delete(key: _seedKey);
      await storage.delete(key: _publicKeyKey);
    }
    final seed = generateEd25519Seed();
    await storage.write(key: _seedKey, value: bytesToHex(seed));
    return seed;
  }
}
