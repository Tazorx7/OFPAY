import 'package:flutter/material.dart';
import '../core/theme.dart';

enum OfpayBadgeVariant {
  defaultVariant,
  secondary,
  outline,
  pending,
  confirmed,
  rejected,
}

class OfpayBadge extends StatelessWidget {
  final String label;
  final OfpayBadgeVariant variant;
  final Widget? icon;

  const OfpayBadge({
    super.key,
    required this.label,
    this.variant = OfpayBadgeVariant.defaultVariant,
    this.icon,
  });

  @override
  Widget build(BuildContext context) {
    Color bg;
    Color fg;
    BorderSide border;

    switch (variant) {
      case OfpayBadgeVariant.defaultVariant:
        bg = OfpayColors.fg;
        fg = OfpayColors.white;
        border = BorderSide.none;
        break;
      case OfpayBadgeVariant.secondary:
        bg = OfpayColors.mutedBg;
        fg = OfpayColors.fg;
        border = BorderSide.none;
        break;
      case OfpayBadgeVariant.outline:
        bg = OfpayColors.white;
        fg = OfpayColors.fg;
        border = const BorderSide(color: OfpayColors.border, width: 0.8);
        break;
      case OfpayBadgeVariant.pending:
        bg = OfpayColors.amberBg;
        fg = OfpayColors.amberFg;
        border = const BorderSide(color: OfpayColors.amberBd, width: 0.8);
        break;
      case OfpayBadgeVariant.confirmed:
        bg = OfpayColors.greenBg;
        fg = OfpayColors.greenFg;
        border = const BorderSide(color: OfpayColors.greenBd, width: 0.8);
        break;
      case OfpayBadgeVariant.rejected:
        bg = OfpayColors.redBg;
        fg = OfpayColors.redFg;
        border = const BorderSide(color: OfpayColors.redBd, width: 0.8);
        break;
    }

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
      decoration: BoxDecoration(
        color: bg,
        borderRadius: BorderRadius.circular(6),
        border:
            border != BorderSide.none ? Border.fromBorderSide(border) : null,
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          if (icon != null) ...[
            icon!,
            const SizedBox(width: 4),
          ],
          Text(
            label,
            style: TextStyle(
              color: fg,
              fontSize: 10,
              fontWeight: FontWeight.w600,
              height: 1.1,
            ),
          ),
        ],
      ),
    );
  }
}
