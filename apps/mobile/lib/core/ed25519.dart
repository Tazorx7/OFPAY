// lib/core/ed25519.dart

import 'dart:math';
import 'dart:typed_data';

import 'package:cryptography/cryptography.dart';

/// Ed25519 primitives for the device identity key.
///
/// This file is the *only* place the app derives a device public key or
/// produces an Ed25519 signature. It holds no key material: the caller owns the
/// 32-byte seed and hands it in per call (§2.3 of `docs/MOBILE_INTEGRATION.md`:
/// the seed stays in secure storage, never crosses the FFI boundary).
///
/// The Rust engine never signs — it owns canonical CBOR, domain separation and
/// the *signing bytes*. Callers pass exactly those bytes here.
///
/// Implemented with `package:cryptography` (pure Dart, no platform channels), so
/// it behaves identically on Android, iOS, desktop and in `flutter test`.
/// Swapping to a hardware-backed Keystore/Keychain signer later means replacing
/// the bodies below; every call site stays put.
final Ed25519 _ed25519 = Ed25519();

/// Length of an Ed25519 seed (private scalar seed) in bytes.
const int ed25519SeedBytes = 32;

/// Length of an Ed25519 public key in bytes.
const int ed25519PublicKeyBytes = 32;

/// Length of an Ed25519 signature in bytes.
const int ed25519SignatureBytes = 64;

/// Cryptographically secure 32-byte seed for a fresh device identity key.
Uint8List generateEd25519Seed() {
  final random = Random.secure();
  final seed = Uint8List(ed25519SeedBytes);
  for (var i = 0; i < seed.length; i++) {
    seed[i] = random.nextInt(256);
  }
  return seed;
}

/// Derives the 32-byte Ed25519 public key for [seed].
Future<Uint8List> ed25519PublicKeyFromSeed(Uint8List seed) async {
  _checkSeed(seed);
  final keyPair = await _ed25519.newKeyPairFromSeed(seed);
  final publicKey = await keyPair.extractPublicKey();
  return Uint8List.fromList(publicKey.bytes);
}

/// Signs [message] with [seed]; returns the 64-byte Ed25519 signature.
Future<Uint8List> ed25519Sign({
  required Uint8List seed,
  required Uint8List message,
}) async {
  _checkSeed(seed);
  final keyPair = await _ed25519.newKeyPairFromSeed(seed);
  final signature = await _ed25519.sign(message, keyPair: keyPair);
  return Uint8List.fromList(signature.bytes);
}

void _checkSeed(Uint8List seed) {
  if (seed.length != ed25519SeedBytes) {
    throw ArgumentError.value(
      seed.length,
      'seed',
      'Ed25519 seed must be $ed25519SeedBytes bytes',
    );
  }
}
