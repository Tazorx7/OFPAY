import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/allowance.dart';

OfflineAllowance _allowance({
  int max = 3000,
  int spent = 0,
  int notBefore = 1000,
  int expiresAt = 5000,
  String mode = 'multi_spend',
}) {
  return OfflineAllowance(
    id: '00000000-0000-4000-8000-000000000001',
    maxAmount: Pesewas(max),
    spentAmount: Pesewas(spent),
    expiry: DateTime.fromMillisecondsSinceEpoch(expiresAt * 1000, isUtc: true),
    deviceId: 'dev_1',
    nonceB64: 'bm9uY2U=',
    signatureB64: 'c2lnbmF0dXJl',
    issuerKeyId: '0011223344556677',
    notBefore: notBefore,
    mode: mode,
  );
}

void main() {
  group('OfflineAllowance local spend rules', () {
    test('enforces the remaining cap', () {
      final allowance = _allowance(max: 1000, spent: 400);
      expect(allowance.availableAmount, const Pesewas(600));
      expect(
        allowance.validateSpend(amountMinor: 601, nowSeconds: 2000),
        contains('offline allowance'),
      );
      expect(allowance.validateSpend(amountMinor: 600, nowSeconds: 2000), null);
    });

    test('rejects spends at or after expires_at', () {
      final allowance = _allowance(expiresAt: 5000);
      expect(allowance.validateSpend(amountMinor: 100, nowSeconds: 4999), null);
      expect(
        allowance.validateSpend(amountMinor: 100, nowSeconds: 5000),
        contains('expired'),
      );
      expect(allowance.isExpiredAt(5000), isTrue);
      expect(allowance.isExpiredAt(4999), isFalse);
    });

    test('rejects spends before not_before', () {
      final allowance = _allowance(notBefore: 1500);
      expect(allowance.isNotYetValidAt(1499), isTrue);
      expect(
        allowance.validateSpend(amountMinor: 100, nowSeconds: 1499),
        contains('not valid yet'),
      );
      expect(allowance.validateSpend(amountMinor: 100, nowSeconds: 1500), null);
    });

    test('single_use allowances cannot be spent twice', () {
      final fresh = _allowance(mode: 'single_use', max: 1000, spent: 0);
      expect(fresh.validateSpend(amountMinor: 1000, nowSeconds: 2000), null);

      final used = _allowance(mode: 'single_use', max: 1000, spent: 1);
      expect(
        used.validateSpend(amountMinor: 1, nowSeconds: 2000),
        contains('single-use'),
      );
    });

    test('rejects unsigned allowances and non-positive amounts', () {
      final unsigned = OfflineAllowance(
        id: 'allw',
        maxAmount: const Pesewas(1000),
        spentAmount: Pesewas.zero,
        expiry: DateTime.fromMillisecondsSinceEpoch(5000 * 1000, isUtc: true),
        deviceId: 'dev_1',
      );
      expect(
        unsigned.validateSpend(amountMinor: 100, nowSeconds: 2000),
        contains('signed offline allowance'),
      );
      final signed = _allowance();
      expect(
        signed.validateSpend(amountMinor: 0, nowSeconds: 2000),
        contains('greater than zero'),
      );
    });

    test('payment expiry is capped at the allowance expiry', () {
      final longAllowance = _allowance(expiresAt: 10000);
      expect(longAllowance.paymentExpiresAt(2000), 5600);

      final shortAllowance = _allowance(expiresAt: 3000);
      expect(shortAllowance.paymentExpiresAt(2000), 3000);
    });
  });
}
