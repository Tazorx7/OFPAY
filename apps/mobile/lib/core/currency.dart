import 'package:intl/intl.dart';

/// Represents money in integer minor units (pesewas) to avoid any floating-point issues.
/// GH₵ 1.00 = 100 pesewas.
class Pesewas implements Comparable<Pesewas> {
  final int amount;

  const Pesewas(this.amount);

  static const Pesewas zero = Pesewas(0);

  factory Pesewas.fromCedisAndPesewas(int cedis, [int pesewas = 0]) {
    return Pesewas(cedis * 100 + pesewas);
  }

  factory Pesewas.parse(String text) {
    final cleaned = text.replaceAll(RegExp(r'[^\d.]'), '').trim();
    if (cleaned.isEmpty) return Pesewas.zero;
    final parts = cleaned.split('.');
    final cedis = int.tryParse(parts[0]) ?? 0;
    int minor = 0;
    if (parts.length > 1) {
      final minorStr = parts[1].padRight(2, '0').substring(0, 2);
      minor = int.tryParse(minorStr) ?? 0;
    }
    return Pesewas(cedis * 100 + minor);
  }

  Pesewas operator +(Pesewas other) => Pesewas(amount + other.amount);
  Pesewas operator -(Pesewas other) => Pesewas(amount - other.amount);

  bool operator >(Pesewas other) => amount > other.amount;
  bool operator >=(Pesewas other) => amount >= other.amount;
  bool operator <(Pesewas other) => amount < other.amount;
  bool operator <=(Pesewas other) => amount <= other.amount;

  @override
  bool operator ==(Object other) =>
      identical(this, other) || (other is Pesewas && amount == other.amount);

  @override
  int get hashCode => amount.hashCode;

  @override
  int compareTo(Pesewas other) => amount.compareTo(other.amount);

  /// Formats the integer pesewas as "GH₵ 1,280.50" or "GH₵ 30.00"
  String formatGhs({bool includePrefix = true}) {
    final isNegative = amount < 0;
    final absAmount = amount.abs();
    final cedis = absAmount ~/ 100;
    final pesewas = absAmount % 100;

    final formatter = NumberFormat('#,##0');
    final formattedCedis = formatter.format(cedis);
    final formattedPesewas = pesewas.toString().padLeft(2, '0');

    final sign = isNegative ? '-' : '';
    final prefix = includePrefix ? 'GH₵ ' : '';
    return '$sign$prefix$formattedCedis.$formattedPesewas';
  }

  @override
  String toString() => formatGhs();
}
