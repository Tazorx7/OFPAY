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

  /// The ABI version reported by the loaded native library.
  int get abiVersion => _b.abiVersion();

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

  Map<String, dynamic> decodeQr(String qrHex) => _plainJson(_b.decodeQr, qrHex);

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

  // ---- device identity / wallet card (ABI 2 additions) ----------------------

  /// 8-byte `key_id` hex of an Ed25519 public key (the id the API stores).
  String keyId(String publicKeyHex) =>
      _json(_b.keyId, {'public_key': publicKeyHex})['key_id_hex'] as String;

  /// `ofpay/challenge/v1` bytes to sign for device enrolment or rotation.
  String challengeSigningBytesHex(Map<String, Object?> challenge) =>
      _json(_b.challengeSigningBytes, challenge)['signing_bytes_hex'] as String;

  /// `ofpay/wallet-id/v1` bytes the recipient signs for its wallet card.
  String walletIdSigningBytesHex(Map<String, Object?> walletId) =>
      _json(_b.walletIdSigningBytes, walletId)['signing_bytes_hex'] as String;

  /// Encodes a signed `OFPAYW1` wallet card and returns its hex.
  String encodeWalletIdQrHex({
    required Map<String, Object?> walletId,
    required String signatureHex,
  }) =>
      _json(_b.encodeWalletIdQr, {
        ...walletId,
        'signature_hex': signatureHex,
      })['qr_hex'] as String;

  /// Decodes an `OFPAYW1` wallet card without verifying it (preview only).
  Map<String, dynamic> decodeWalletIdQr(String qrHex) =>
      _plainJson(_b.decodeWalletIdQr, qrHex);

  /// Verifies an `OFPAYW1` wallet card against the recipient device key.
  ///
  /// Returns the decoded card fields (`wallet_id_hex`, `device_id_hex`,
  /// `key_id_hex`, `expires_at`, `valid`) or throws [PayEngineException].
  Map<String, dynamic> verifyWalletIdQr({
    required String qrHex,
    required String publicKeyHex,
    required int serverNow,
  }) =>
      _json(_b.verifyWalletIdQr, {
        'qr_hex': qrHex,
        'public_key_hex': publicKeyHex,
        'server_now': serverNow,
      });

  // ---- hex conveniences ----------------------------------------------------

  String paymentSigningBytesHex(Map<String, Object?> payment) =>
      paymentSigningBytes(payment)['signing_bytes_hex'] as String;

  String allowanceHashHex(Map<String, Object?> allowance) =>
      allowanceHash(allowance)['allowance_hash_hex'] as String;

  String txIdHex(Map<String, Object?> payment) =>
      txIdFromPayment(payment)['tx_id'] as String;

  String encodeQrHex({
    required Map<String, Object?> payment,
    required String paymentSignatureHex,
    required Map<String, Object?> allowance,
    required String allowanceSignatureHex,
  }) =>
      encodeQr(
        payment: payment,
        paymentSignatureHex: paymentSignatureHex,
        allowance: allowance,
        allowanceSignatureHex: allowanceSignatureHex,
      )['qr_hex'] as String;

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
    final inputPtr = allocateCString(input);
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

/// Allocates a NUL-terminated UTF-8 C string. The caller must free it.
Pointer<Int8> allocateCString(String input) {
  final bytes = utf8.encode(input);
  final ptr = malloc<Int8>(bytes.length + 1);
  final view = ptr.asTypedList(bytes.length + 1);
  view.setRange(0, bytes.length, bytes);
  view[bytes.length] = 0;
  return ptr;
}

String _pointerToString(Pointer<Int8> ptr) {
  final bytes = <int>[];
  var i = 0;
  while (ptr[i] != 0) {
    bytes.add(ptr[i]);
    i++;
  }
  return utf8.decode(bytes, allowMalformed: true);
}
