import '../core/currency.dart';

class OfflineAllowance {
  final String id;
  final Pesewas maxAmount;
  final Pesewas spentAmount;
  final DateTime expiry;
  final String deviceId;

  const OfflineAllowance({
    required this.id,
    required this.maxAmount,
    required this.spentAmount,
    required this.expiry,
    required this.deviceId,
  });

  Pesewas get availableAmount {
    final remaining = maxAmount.amount - spentAmount.amount;
    return Pesewas(remaining > 0 ? remaining : 0);
  }

  double get remainingFraction {
    if (maxAmount.amount == 0) return 0.0;
    return (availableAmount.amount / maxAmount.amount).clamp(0.0, 1.0);
  }

  bool get isExpired => DateTime.now().isAfter(expiry);

  OfflineAllowance copyWith({
    String? id,
    Pesewas? maxAmount,
    Pesewas? spentAmount,
    DateTime? expiry,
    String? deviceId,
  }) {
    return OfflineAllowance(
      id: id ?? this.id,
      maxAmount: maxAmount ?? this.maxAmount,
      spentAmount: spentAmount ?? this.spentAmount,
      expiry: expiry ?? this.expiry,
      deviceId: deviceId ?? this.deviceId,
    );
  }
}
