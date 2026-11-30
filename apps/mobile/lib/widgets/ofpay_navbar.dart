import 'package:flutter/material.dart';
import '../core/theme.dart';

class OfpayNavBar extends StatelessWidget {
  final int currentIndex;
  final ValueChanged<int> onSelect;

  const OfpayNavBar({
    super.key,
    required this.currentIndex,
    required this.onSelect,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      decoration: const BoxDecoration(
        color: OfpayColors.white,
        border: Border(
          top: BorderSide(color: OfpayColors.border, width: 0.8),
        ),
      ),
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: SafeArea(
        top: false,
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceAround,
          children: [
            _buildNavItem(
              index: 0,
              icon: Icons.account_balance_wallet_outlined,
              activeIcon: Icons.account_balance_wallet,
              label: 'Wallet',
            ),
            _buildNavItem(
              index: 1,
              icon: Icons.history_outlined,
              activeIcon: Icons.history,
              label: 'Activity',
            ),
            _buildNavItem(
              index: 2,
              icon: Icons.shield_outlined,
              activeIcon: Icons.shield,
              label: 'Security',
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildNavItem({
    required int index,
    required IconData icon,
    required IconData activeIcon,
    required String label,
  }) {
    final isSelected = currentIndex == index;
    final color = isSelected ? OfpayColors.fg : OfpayColors.muted;

    return InkWell(
      onTap: () => onSelect(index),
      borderRadius: BorderRadius.circular(OfpayRadius.small),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(
              isSelected ? activeIcon : icon,
              size: 20,
              color: color,
            ),
            const SizedBox(height: 3),
            Text(
              label,
              style: TextStyle(
                color: color,
                fontSize: 10,
                fontWeight: isSelected ? FontWeight.bold : FontWeight.normal,
              ),
            ),
          ],
        ),
      ),
    );
  }
}
