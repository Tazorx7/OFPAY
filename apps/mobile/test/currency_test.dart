import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/currency.dart';

void main() {
  group('Pesewas currency tests', () {
    test('converts from cedis and pesewas correctly', () {
      final p1 = Pesewas.fromCedisAndPesewas(30, 0);
      expect(p1.amount, equals(3000));

      final p2 = Pesewas.fromCedisAndPesewas(1280, 50);
      expect(p2.amount, equals(128050));
    });

    test('formats GHS amounts correctly with comma separation', () {
      expect(const Pesewas(3000).formatGhs(), equals('GH₵ 30.00'));
      expect(const Pesewas(128050).formatGhs(), equals('GH₵ 1,280.50'));
      expect(const Pesewas(25).formatGhs(), equals('GH₵ 0.25'));
      expect(const Pesewas(0).formatGhs(), equals('GH₵ 0.00'));
      expect(const Pesewas(-2500).formatGhs(), equals('-GH₵ 25.00'));
    });

    test('performs exact integer arithmetic without float drift', () {
      const a = Pesewas(100); // GH₵ 1.00
      const b = Pesewas(200); // GH₵ 2.00
      expect((a + b).amount, equals(300));
      expect((b - a).amount, equals(100));

      expect(b > a, isTrue);
      expect(a < b, isTrue);
      expect(a == const Pesewas(100), isTrue);
    });

    test('parses textual inputs safely', () {
      expect(Pesewas.parse('25.00').amount, equals(2500));
      expect(Pesewas.parse('1,280.50').amount, equals(128050));
      expect(Pesewas.parse('GH₵ 500').amount, equals(50000));
      expect(Pesewas.parse('invalid').amount, equals(0));
    });
  });
}
