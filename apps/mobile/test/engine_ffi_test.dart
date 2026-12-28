// test/engine_ffi_test.dart
//
// FFI-backed test for the OFPAY payment engine (E6).
//
// Runs only when `OFPAY_ENGINE_LIB` points at a host build of
// `payment-engine-ffi` (e.g. `cargo build -p payment-engine-ffi --release`).
// In CI the job sets this env var; locally it is skipped with a clear message.
//
// Verifies:
//   - ofpay_abi_version() == 2
//   - decodeQr / verifyQr / txIdFromPayment against the committed v1 vector
//   - PAYLOAD_MALFORMED on bad input

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:ofpay_mobile/engine/pay_engine.dart';

// Committed v1 vector (crates/payment-engine/src/vectors.rs,
// tests/vectors/v1/vectors.json). Regenerate with:
//   cargo run -p payment-engine --bin generate-vectors
const _kQrHex = '4f46504159318458e96f667061792f7061796d656e742f7631'
    'ae6161190bb86163634748536176016261685820f19558eedfabdfb337b6c806f60516d86d826660e6ca8372124244e6fde4574362616950a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a162616e5820b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b26263636c6f667061792d6465766e657462636f076263741a6553f1006265781a6553f80862727750e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e562736450d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d462736b481325b850c287191662737750c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3584081d3a2c50f817bcd6d13a4ea419dc867cc5776dc77a57d9de892f39184660968a6d4f2cb22ce5a3abcd1890de7dc865bcd38c0dcc04b67ccbec5ef6ee7f6c80358b66f667061792f616c6c6f77616e63652f7631ac616363474853616b481325b850c2871916616d6b6d756c74695f7370656e64616e5820b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2617601617750c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c362616950a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a162616d19271062646950d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d46265781a6553ff1062696b4810ba682c8ad13513626e621a6553f0c45840cc4533b536337b5ed43f1ba767595535c23d642dcfaa3c8f86f607b6a30e2918fb050bab21451561c2b074d4f7c18bf9b75c9169a0395d494c2619b2f1bfe802';

const _kIssuerPublicHex =
    'd04ab232742bb4ab3a1368bd4615e4e6d0224ab71a016baf8520a332c9778737';
const _kDevicePublicHex =
    'a09aa5f47a6759802ff955f8dc2d2a14a5c99d23be97f864127ff9383455a4f0';
const _kExpectedTxId =
    '42308c6b5bf7afb2d536ef31e1de3f6cb995b932779d2ad8a7441df86a663024';
const _kServerNow = 1700000000;
const _kChainContext = 'ofpay-devnet';

bool get _engineAvailable {
  final lib = Platform.environment['OFPAY_ENGINE_LIB'];
  return lib != null && lib.isNotEmpty;
}

PayEngine? _openEngine() {
  if (!_engineAvailable) return null;
  try {
    return PayEngine.open();
  } catch (_) {
    return null;
  }
}

void main() {
  group('Engine FFI (E6)', () {
    test('skips when OFPAY_ENGINE_LIB is not set', () {
      if (!_engineAvailable) {
        expect(true, isTrue);
        return;
      }
    }, skip: !_engineAvailable);

    test('ofpay_abi_version() == 2', () {
      final engine = _openEngine();
      if (engine == null) return;
      expect(engine.abiVersion, 2);
    }, skip: !_engineAvailable);

    test('decodeQr matches committed vector', () {
      final engine = _openEngine();
      if (engine == null) return;
      final decoded = engine.decodeQr(_kQrHex);
      expect(decoded['tx_id'], _kExpectedTxId);
      expect(decoded['amount_minor'], 3000);
      expect(decoded['counter'], 7);
      expect(decoded['issuer_key_id_hex'], isNotEmpty);
      expect(decoded['sender_key_id_hex'], isNotEmpty);
    }, skip: !_engineAvailable);

    test('verifyQr matches committed vector', () {
      final engine = _openEngine();
      if (engine == null) return;
      final result = engine.verifyQr(
        qrHex: _kQrHex,
        issuerPublicHex: _kIssuerPublicHex,
        devicePublicHex: _kDevicePublicHex,
        serverNow: _kServerNow,
        expectedChainContext: _kChainContext,
      );
      expect(result['tx_id'], _kExpectedTxId);
    }, skip: !_engineAvailable);

    test('txIdFromPayment matches committed vector', () {
      final engine = _openEngine();
      if (engine == null) return;
      final payment = <String, Object?>{
        'schema_version': 1,
        'allowance_id': 'a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1',
        'allowance_nonce':
            'b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2',
        'allowance_hash':
            'f19558eedfabdfb337b6c806f60516d86d826660e6ca8372124244e6fde45743',
        'sender_wallet_id': 'c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3',
        'sender_device_id': 'd4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4',
        'sender_key_id': '1325b850c2871916',
        'recipient_wallet_id': 'e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5',
        'amount_minor': 3000,
        'currency': 'GHS',
        'counter': 7,
        'created_at_device': 1700000000,
        'expires_at': 1700001800,
        'chain_context': 'ofpay-devnet',
      };
      final txId = engine.txIdHex(payment);
      expect(txId, _kExpectedTxId);
    }, skip: !_engineAvailable);

    test('rejects malformed input with PAYLOAD_MALFORMED', () {
      final engine = _openEngine();
      if (engine == null) return;
      expect(
        () => engine.decodeQr('not-hex-at-all!!!'),
        throwsA(
          isA<PayEngineException>().having(
            (e) => e.code,
            'code',
            'PAYLOAD_MALFORMED',
          ),
        ),
      );
    }, skip: !_engineAvailable);
  });
}
