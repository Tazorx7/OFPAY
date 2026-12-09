// lib/engine/pay_engine.dart
import 'dart:convert';
import 'dart:ffi';

import 'package:ffi/ffi.dart';

import 'bindings.dart';
import 'library.dart';

class PayEngineException implements Exception {
  const PayEngineException(this.code, this.message);
  final String code;
  final String message;

  @override
  String toString() => 'PayEngineException($code): $message';
}

final class PayEngine {
  PayEngine._(this._b) {
    final version = _b.abiVersion();
    if (version != EngineBindings.supportedAbi) {
      throw StateError(
        'OFPAY engine ABI $version, expected ${EngineBindings.supportedAbi}',
      );
    }
  }

  factory PayEngine.open() => PayEngine._(EngineBindings(openEngineLibrary()));

  final EngineBindings _b;

  // ---- creation / preflight ------------------------------------------------

  Map<String, dynamic> paymentSigningBytes(Map<String, Object?> payment) =>
      _json(_b.paymentSigningBytes, payment);

  Map<String, dynamic> allowanceSigningBytes(Map<String, Object?> allowance) =>
      _json(_b.allowanceSigningBytes, allowance);

  Map<String, dynamic> allowanceHash(Map<String, Object?> allowance) =>
      _json(_b.allowanceHash, allowance);

  Map<String, dynamic> txIdFromPayment(Map<String, Object?> payment) =>
      _json(_b.txIdFromPaymentJson, payment);

  Map<String, dynamic> encodeQr({
    required Map<String, Object?> payment,
    required String paymentSignatureHex,
    required Map<String, Object?> allowance,
    required String allowanceSignatureHex,
  }) =>
      _json(_b.encodeQr, {
        'payment': payment,
        'payment_signature_hex': paymentSignatureHex,
        'allowance': allowance,
        'allowance_signature_hex': allowanceSignatureHex,
      });

  Map<String, dynamic> checkTxId({
    required Map<String, Object?> payment,
    required String submittedTxId,
  }) =>
      _json(_b.checkTxId, {
        'payment': payment,
        'submitted_tx_id': submittedTxId,
      });

  // ---- decode / verify -----------------------------------------------------

  Map<String, dynamic> decodeQr(String qrHex) =>
      _plainJson(_b.decodeQr, qrHex);

  Map<String, dynamic> verifyQr({
    required String qrHex,
    required String issuerPublicHex,
    required String devicePublicHex,
    required int serverNow,
    required String expectedChainContext,
  }) =>
      _json(_b.verifyQr, {
        'qr_hex': qrHex,
        'issuer_public_hex': issuerPublicHex,
        'device_public_hex': devicePublicHex,
        'server_now': serverNow,
        'expected_chain_context': expectedChainContext,
      });

  // ---- plumbing ------------------------------------------------------------

  Map<String, dynamic> _json(
    Pointer<Int8> Function(Pointer<Int8>) fn,
    Object input,
  ) =>
      _plainJson(fn, jsonEncode(input));

  Map<String, dynamic> _plainJson(
    Pointer<Int8> Function(Pointer<Int8>) fn,
    String input,
  ) {
    final inputBytes = utf8.encode(input);
    final inputPtr = malloc<Int8>(inputBytes.length);
    inputPtr.asTypedList(inputBytes.length).setAll(0, inputBytes);
    Pointer<Int8> output = nullptr;
    try {
      output = fn(inputPtr);
      if (output == nullptr) {
        throw const PayEngineException('ENGINE_NULL', 'engine returned null');
      }
      final decoded = jsonDecode(_pointerToString(output));
      if (decoded is! Map<String, dynamic>) {
        throw const PayEngineException(
          'PAYLOAD_MALFORMED',
          'engine returned a non-object envelope',
        );
      }
      if (decoded['ok'] != true) {
        final error = decoded['error'];
        final code = (error is Map && error['code'] is String)
            ? error['code'] as String
            : 'ENGINE_ERROR';
        final message = (error is Map && error['message'] is String)
            ? error['message'] as String
            : 'engine call failed';
        throw PayEngineException(code, message);
      }
      final data = decoded['data'];
      if (data is! Map<String, dynamic>) {
        throw const PayEngineException(
          'PAYLOAD_MALFORMED',
          'engine returned no data object',
        );
      }
      return data;
    } finally {
      if (output != nullptr) _b.stringFree(output);
      malloc.free(inputPtr);
    }
  }
}

String _pointerToString(Pointer<Int8> ptr) {
  final bytes = <int>[];
  var i = 0;
  while (ptr[i] != 0) {
    bytes.add(ptr[i]);
    i++;
  }
  return String.fromCharCodes(bytes);
}
