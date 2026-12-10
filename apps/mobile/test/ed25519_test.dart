import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/ed25519.dart';
import 'package:ofpay_mobile/core/encoding.dart';

/// RFC 8032 §7.1 test vectors — proof that the device signer's primitive is
/// real Ed25519 and not a placeholder.
void main() {
  final vectors =
      <({String seed, String publicKey, String message, String signature})>[
    (
      seed: '9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60',
      publicKey:
          'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
      message: '',
      signature:
          'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
              '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
    ),
    (
      seed: '4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb',
      publicKey:
          '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
      message: '72',
      signature:
          '92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da'
              '085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00',
    ),
    (
      seed: 'c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7',
      publicKey:
          'fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025',
      message: 'af82',
      signature:
          '6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac'
              '18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a',
    ),
  ];

  for (final vector in vectors) {
    test('RFC 8032 vector: message "${vector.message}"', () async {
      final seed = hexToBytes(vector.seed);
      final message = hexToBytes(vector.message);

      expect(
          bytesToHex(await ed25519PublicKeyFromSeed(seed)), vector.publicKey);
      expect(
        bytesToHex(await ed25519Sign(seed: seed, message: message)),
        vector.signature,
      );
    });
  }

  test('signatures are 64 bytes and differ per message', () async {
    final seed = generateEd25519Seed();
    expect(seed.length, ed25519SeedBytes);
    expect(seed.toSet().length, greaterThan(1), reason: 'seed is random');

    final first = await ed25519Sign(
      seed: seed,
      message: hexToBytes('00'),
    );
    final second = await ed25519Sign(
      seed: seed,
      message: hexToBytes('01'),
    );

    expect(first.length, ed25519SignatureBytes);
    expect(second.length, ed25519SignatureBytes);
    expect(first, isNot(equals(second)));
  });

  test('a non-32-byte seed is rejected instead of silently used', () {
    expect(
      () => ed25519PublicKeyFromSeed(hexToBytes('00')),
      throwsA(isA<ArgumentError>()),
    );
  });
}
