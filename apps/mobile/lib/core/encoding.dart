// lib/core/encoding.dart
//
// Small byte encoders shared by the API client and the engine bridge.
//
// The engine speaks lower-case hex for every byte field, while the REST API
// uses standard (padded) base64 and canonical UUID strings. Nothing here does
// cryptography — it only moves bytes between those three representations.
import 'dart:convert';
import 'dart:typed_data';

/// Lower-case hex (no prefix) of [bytes].
String bytesToHex(List<int> bytes) {
  final out = StringBuffer();
  for (final b in bytes) {
    out.write((b & 0xff).toRadixString(16).padLeft(2, '0'));
  }
  return out.toString();
}

/// Decodes a hex string into bytes. Throws [FormatException] on bad input.
Uint8List hexToBytes(String hex) {
  final clean = hex.trim();
  if (clean.length.isOdd) {
    throw FormatException('hex string has an odd length', clean);
  }
  final out = Uint8List(clean.length ~/ 2);
  for (var i = 0; i < out.length; i++) {
    final byte = int.tryParse(clean.substring(i * 2, i * 2 + 2), radix: 16);
    if (byte == null) throw FormatException('invalid hex byte', clean);
    out[i] = byte;
  }
  return out;
}

/// Standard base64 (the API's byte fields) to hex (the engine's byte fields).
String base64ToHex(String b64) => bytesToHex(base64.decode(b64));

/// Hex to standard base64.
String hexToBase64(String hex) => base64.encode(hexToBytes(hex));

final RegExp _dashedUuid = RegExp(
  r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-'
  r'[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$',
);
final RegExp _plainUuidHex = RegExp(r'^[0-9a-fA-F]{32}$');

/// 16-byte hex of a UUID, matching Rust's `Uuid::as_bytes()` (big-endian).
///
/// Signed payloads carry ids as raw bytes, so a dashed UUID must be stripped
/// before going over the FFI boundary. Accepts the canonical dashed form or 32
/// plain hex characters. Throws [FormatException] for anything else.
String uuidToHex16(String value) {
  final trimmed = value.trim();
  if (_dashedUuid.hasMatch(trimmed)) {
    return trimmed.replaceAll('-', '').toLowerCase();
  }
  if (_plainUuidHex.hasMatch(trimmed)) return trimmed.toLowerCase();
  throw FormatException('not a UUID', value);
}

/// Canonical dashed UUID string from 16 bytes of hex.
String hex16ToUuid(String hex) {
  final h = hex.trim().toLowerCase();
  if (!_plainUuidHex.hasMatch(h)) {
    throw FormatException('expected 32 hex chars', hex);
  }
  return '${h.substring(0, 8)}-${h.substring(8, 12)}-${h.substring(12, 16)}-'
      '${h.substring(16, 20)}-${h.substring(20)}';
}
