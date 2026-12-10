// lib/widgets/ofpay_qr_view.dart
//
// Byte-mode QR rendering (A5 / C5).
//
// A signed `OFPAY1` / `OFPAYW1` payload is raw CBOR bytes; `qr_hex` is only
// the FFI transport spelling. The QR itself must carry `hexDecode(qr_hex)` in
// byte mode, never the hex string, or bytes >= 0x80 are corrupted and the
// module count doubles.
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../core/encoding.dart';

/// Renders a signed payload's raw bytes with a small QR painter.
class ByteQrView extends StatelessWidget {
  const ByteQrView({
    super.key,
    required this.data,
    this.size = 220,
    this.errorCorrectLevel = QrErrorCorrectLevel.M,
  });

  /// Raw QR bytes (`hexDecode(qr_hex)`), not the hex spelling.
  final Uint8List data;

  /// Side length of the painted code, excluding the white quiet zone.
  final double size;

  final int errorCorrectLevel;

  @override
  Widget build(BuildContext context) {
    Widget code;
    try {
      final qr = QrCode.fromUint8List(
        data: data,
        errorCorrectLevel: errorCorrectLevel,
      );
      code = CustomPaint(
        size: Size.square(size),
        painter: QrPainter.withQr(
          qr: qr,
          gapless: true,
          eyeStyle: const QrEyeStyle(
            eyeShape: QrEyeShape.square,
            color: Colors.black,
          ),
          dataModuleStyle: const QrDataModuleStyle(
            dataModuleShape: QrDataModuleShape.square,
            color: Colors.black,
          ),
        ),
      );
    } catch (_) {
      code = SizedBox.square(
        dimension: size,
        child: const Center(
          child: Text(
            'This code is too large to display.',
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 11, color: Colors.black54),
          ),
        ),
      );
    }

    return Container(
      color: Colors.white,
      padding: const EdgeInsets.all(12),
      child: code,
    );
  }
}

/// Picks byte mode for signed payloads and falls back to the legacy string
/// (`OFPAY_RECV:` / `OFPAY_PAY:`) only when no signed bytes exist.
class OfpayQrView extends StatelessWidget {
  const OfpayQrView({
    super.key,
    required this.qrHex,
    required this.fallbackData,
    this.size = 220,
  });

  /// Hex of the raw signed QR bytes (`''` for the unsigned fallback).
  final String qrHex;

  /// Legacy string content, used only when [qrHex] is empty.
  final String fallbackData;

  final double size;

  @override
  Widget build(BuildContext context) {
    if (qrHex.trim().isNotEmpty) {
      try {
        return ByteQrView(data: hexToBytes(qrHex), size: size);
      } on FormatException {
        // Fall through to the string renderer; a malformed hex field must not
        // crash the screen.
      }
    }
    return QrImageView(
      data: fallbackData,
      version: QrVersions.auto,
      size: size,
      errorCorrectionLevel: QrErrorCorrectLevel.M,
      backgroundColor: Colors.white,
    );
  }
}
