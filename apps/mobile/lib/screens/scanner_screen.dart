// lib/screens/scanner_screen.dart
//
// Camera scanner for `OFPAY1` / `OFPAYW1` QRs (A2).
//
// The payloads are raw CBOR bytes, so the scan path must use the barcode's raw
// bytes. `Barcode.rawValue` decodes them as a string and corrupts every byte
// >= 0x80 (`docs/MOBILE_INTEGRATION.md` §3.6).
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

/// Result of decoding a scanned QR: the caller's value, or null if the code
/// is not an OFPAY payload.
typedef ScanDecoder<T> = Future<T?> Function(Uint8List bytes);

/// Full-screen camera scanner. Pops with the decoded value once [decode]
/// succeeds and shows an inline error (without leaving the camera) otherwise.
class ScannerScreen<T> extends StatefulWidget {
  final String title;
  final String hint;
  final ScanDecoder<T> decode;

  const ScannerScreen({
    super.key,
    required this.title,
    required this.hint,
    required this.decode,
  });

  @override
  State<ScannerScreen<T>> createState() => _ScannerScreenState<T>();
}

class _ScannerScreenState<T> extends State<ScannerScreen<T>> {
  late final MobileScannerController _controller = MobileScannerController(
    formats: const [BarcodeFormat.qrCode],
    detectionSpeed: DetectionSpeed.noDuplicates,
  );

  bool _decoding = false;
  String? _error;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _onDetect(BarcodeCapture capture) async {
    if (_decoding) return;
    final bytes = _rawBytes(capture);
    if (bytes == null) {
      _showInvalidCode();
      return;
    }

    _decoding = true;
    T? result;
    try {
      result = await widget.decode(bytes);
    } catch (_) {
      result = null;
    }
    if (!mounted) return;
    if (result != null) {
      Navigator.of(context).pop(result);
      return;
    }
    _decoding = false;
    _showInvalidCode();
  }

  void _showInvalidCode() {
    if (!mounted) return;
    setState(() {
      _error = "That code isn't an OFPAY code. Ask them to show it again.";
    });
  }

  /// Raw payload bytes; never [Barcode.rawValue].
  Uint8List? _rawBytes(BarcodeCapture capture) {
    for (final barcode in capture.barcodes) {
      final decoded = barcode.rawDecodedBytes;
      if (decoded is DecodedBarcodeBytes) return decoded.bytes;
      if (decoded is DecodedVisionBarcodeBytes) {
        return decoded.bytes ?? decoded.rawBytes;
      }
      // ignore: deprecated_member_use
      if (barcode.rawBytes != null) return barcode.rawBytes;
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: Colors.black,
      appBar: AppBar(
        backgroundColor: Colors.black,
        foregroundColor: Colors.white,
        elevation: 0,
        title: Text(widget.title),
        leading: IconButton(
          icon: const Icon(Icons.close),
          onPressed: () => Navigator.of(context).pop(),
        ),
      ),
      body: SafeArea(
        child: Column(
          children: [
            Expanded(
              child: Stack(
                fit: StackFit.expand,
                children: [
                  MobileScanner(
                    controller: _controller,
                    onDetect: _onDetect,
                    errorBuilder: (context, error) =>
                        _CameraError(error: error),
                  ),
                  IgnorePointer(
                    child: Center(
                      child: Container(
                        width: 250,
                        height: 250,
                        decoration: BoxDecoration(
                          border: Border.all(
                            color: Colors.white.withValues(alpha: 0.85),
                            width: 2,
                          ),
                          borderRadius: BorderRadius.circular(16),
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 16, 20, 20),
              child: Column(
                children: [
                  if (_error != null) ...[
                    Text(
                      _error!,
                      textAlign: TextAlign.center,
                      style: const TextStyle(
                        color: Color(0xFFFFB4AB),
                        fontSize: 12,
                      ),
                    ),
                    const SizedBox(height: 10),
                  ],
                  Text(
                    widget.hint,
                    textAlign: TextAlign.center,
                    style: const TextStyle(
                      color: Colors.white70,
                      fontSize: 12,
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _CameraError extends StatelessWidget {
  final MobileScannerException error;

  const _CameraError({required this.error});

  @override
  Widget build(BuildContext context) {
    final denied = error.errorCode == MobileScannerErrorCode.permissionDenied;
    return ColoredBox(
      color: Colors.black,
      child: Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                denied
                    ? Icons.no_photography_outlined
                    : Icons.camera_alt_outlined,
                color: Colors.white70,
                size: 36,
              ),
              const SizedBox(height: 12),
              Text(
                denied
                    ? 'Allow camera access in system settings to scan codes.'
                    : 'The camera could not be started.',
                textAlign: TextAlign.center,
                style: const TextStyle(color: Colors.white70, fontSize: 12),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
