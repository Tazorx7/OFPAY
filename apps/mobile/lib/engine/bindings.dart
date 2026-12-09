// lib/engine/bindings.dart
import 'dart:ffi';

typedef _StringFnNative = Pointer<Int8> Function(Pointer<Int8>);
typedef _StringFn = Pointer<Int8> Function(Pointer<Int8>);
typedef _VersionNative = Uint32 Function();
typedef _Version = int Function();
typedef _FreeNative = Void Function(Pointer<Int8>);
typedef _Free = void Function(Pointer<Int8>);

final class EngineBindings {
  EngineBindings(DynamicLibrary lib)
      : abiVersion =
            lib.lookupFunction<_VersionNative, _Version>('ofpay_abi_version'),
        stringFree =
            lib.lookupFunction<_FreeNative, _Free>('ofpay_string_free'),
        txIdFromPaymentJson = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_tx_id_from_payment_json'),
        txIdFromPaymentCborHex = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_tx_id_from_payment_cbor_hex'),
        paymentSigningBytes = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_payment_signing_bytes'),
        allowanceSigningBytes = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_allowance_signing_bytes'),
        allowanceHash = lib.lookupFunction<_StringFnNative, _StringFn>(
            'ofpay_allowance_hash'),
        encodeQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_encode_qr'),
        decodeQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_decode_qr'),
        verifyQr =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_verify_qr'),
        checkTxId =
            lib.lookupFunction<_StringFnNative, _StringFn>('ofpay_check_tx_id');

  static const supportedAbi = 2;

  final int Function() abiVersion;
  final void Function(Pointer<Int8>) stringFree;
  final Pointer<Int8> Function(Pointer<Int8>) txIdFromPaymentJson;
  final Pointer<Int8> Function(Pointer<Int8>) txIdFromPaymentCborHex;
  final Pointer<Int8> Function(Pointer<Int8>) paymentSigningBytes;
  final Pointer<Int8> Function(Pointer<Int8>) allowanceSigningBytes;
  final Pointer<Int8> Function(Pointer<Int8>) allowanceHash;
  final Pointer<Int8> Function(Pointer<Int8>) encodeQr;
  final Pointer<Int8> Function(Pointer<Int8>) decodeQr;
  final Pointer<Int8> Function(Pointer<Int8>) verifyQr;
  final Pointer<Int8> Function(Pointer<Int8>) checkTxId;
}
