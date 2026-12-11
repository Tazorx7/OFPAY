// lib/engine/library.dart
import 'dart:ffi';
import 'dart:io';

/// Open the OFPAY payment engine native library.
///
/// On Android/iOS the library is bundled with the app. On desktop/CI,
/// override with `OFPAY_ENGINE_LIB` pointing at a host build.
DynamicLibrary openEngineLibrary() {
  final override = Platform.environment['OFPAY_ENGINE_LIB'];
  if (override != null && override.isNotEmpty) {
    return DynamicLibrary.open(override);
  }
  if (Platform.isAndroid) {
    return DynamicLibrary.open('libpayment_engine_ffi.so');
  }
  if (Platform.isIOS) {
    // Static archive linked into the Runner; symbols live in the process image.
    return DynamicLibrary.process();
  }
  if (Platform.isLinux) {
    return DynamicLibrary.open('libpayment_engine_ffi.so');
  }
  if (Platform.isMacOS) {
    return DynamicLibrary.open('libpayment_engine_ffi.dylib');
  }
  if (Platform.isWindows) {
    return DynamicLibrary.open('payment_engine_ffi.dll');
  }
  throw UnsupportedError('OFPAY engine is not available on this platform');
}
