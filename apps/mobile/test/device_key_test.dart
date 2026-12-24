import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/models/api_models.dart';

DeviceKeyResponse _key({
  String status = 'active',
  DateTime? validFrom,
  DateTime? validTo,
}) {
  return DeviceKeyResponse(
    keyId: '0011223344556677',
    deviceId: '11111111-1111-4111-8111-111111111111',
    publicKeyB64: 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',
    status: status,
    validFrom: validFrom,
    validTo: validTo,
  );
}

void main() {
  group('DeviceKeyResponse.isUsableAt (E10)', () {
    final now = DateTime.utc(2026, 12, 20, 12);

    test('active keys with no upper bound are usable', () {
      expect(_key().isUsableAt(now), isTrue);
    });

    test('revoked keys are never usable', () {
      expect(_key(status: 'revoked').isUsableAt(now), isFalse);
      expect(
        _key(
          status: 'revoked',
          validFrom: now.subtract(const Duration(hours: 1)),
          validTo: now.add(const Duration(hours: 1)),
        ).isUsableAt(now),
        isFalse,
      );
    });

    test('unknown statuses fail closed', () {
      expect(_key(status: 'pending').isUsableAt(now), isFalse);
      expect(_key(status: '').isUsableAt(now), isFalse);
    });

    test('enforces valid_from and valid_to bounds', () {
      final future = _key(validFrom: now.add(const Duration(minutes: 1)));
      expect(future.isUsableAt(now), isFalse);
      expect(future.isUsableAt(now.add(const Duration(minutes: 2))), isTrue);

      final past = _key(validTo: now.subtract(const Duration(seconds: 1)));
      expect(past.isUsableAt(now), isFalse);

      final boundary = _key(validTo: now);
      expect(boundary.isUsableAt(now), isFalse);
    });

    test('retired keys remain usable inside their overlap window', () {
      final retired = _key(
        status: 'retired',
        validFrom: now.subtract(const Duration(minutes: 5)),
        validTo: now.add(const Duration(minutes: 5)),
      );
      expect(retired.isUsableAt(now), isTrue);
      expect(
        retired.isUsableAt(now.add(const Duration(minutes: 6))),
        isFalse,
      );
    });
  });
}
