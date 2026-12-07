import 'package:flutter/material.dart';
import '../core/theme.dart';

class OfpayCard extends StatelessWidget {
  final Widget child;
  final EdgeInsetsGeometry padding;
  final bool hasShadow;

  const OfpayCard({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.all(12),
    this.hasShadow = false,
  });

  @override
  Widget build(BuildContext context) {
    return Container(
      width: double.infinity,
      padding: padding,
      decoration: BoxDecoration(
        color: OfpayColors.white,
        borderRadius: BorderRadius.circular(OfpayRadius.card),
        border: Border.all(color: OfpayColors.border, width: 0.8),
        boxShadow: hasShadow
            ? [
                BoxShadow(
                  color: Colors.black.withOpacity(0.04),
                  blurRadius: 8,
                  offset: const Offset(0, 2),
                )
              ]
            : null,
      ),
      child: child,
    );
  }
}

class OfpayCardRow extends StatelessWidget {
  final String label;
  final String value;
  final Widget? trailing;

  const OfpayCardRow({
    super.key,
    required this.label,
    required this.value,
    this.trailing,
  });

  @override
  Widget build(BuildContext context) {
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceBetween,
      children: [
        Text(
          label,
          style: const TextStyle(
            color: OfpayColors.muted,
            fontSize: 11,
          ),
        ),
        trailing ??
            Text(
              value,
              style: const TextStyle(
                color: OfpayColors.fg,
                fontSize: 11,
                fontWeight: FontWeight.w600,
              ),
            ),
      ],
    );
  }
}

class OfpayProgress extends StatelessWidget {
  final double fraction; // 0.0 to 1.0
  final double height;

  const OfpayProgress({
    super.key,
    required this.fraction,
    this.height = 4.0,
  });

  @override
  Widget build(BuildContext context) {
    final clamped = fraction.clamp(0.0, 1.0);
    return LayoutBuilder(
      builder: (context, constraints) {
        final totalWidth = constraints.maxWidth;
        final filledWidth = totalWidth * clamped;

        return Container(
          width: totalWidth,
          height: height,
          decoration: BoxDecoration(
            color: OfpayColors.track,
            borderRadius: BorderRadius.circular(height / 2),
          ),
          alignment: Alignment.centerLeft,
          child: Container(
            width: filledWidth,
            height: height,
            decoration: BoxDecoration(
              color: OfpayColors.fg,
              borderRadius: BorderRadius.circular(height / 2),
            ),
          ),
        );
      },
    );
  }
}
