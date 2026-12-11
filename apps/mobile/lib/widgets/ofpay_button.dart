import 'package:flutter/material.dart';
import '../core/theme.dart';

enum OfpayButtonVariant {
  primary,
  secondary,
  outline,
  ghost,
  destructive,
}

class OfpayButton extends StatelessWidget {
  final String text;
  final VoidCallback? onPressed;
  final OfpayButtonVariant variant;
  final bool isFullWidth;
  final Widget? icon;
  final bool isLoading;

  const OfpayButton({
    super.key,
    required this.text,
    required this.onPressed,
    this.variant = OfpayButtonVariant.primary,
    this.isFullWidth = true,
    this.icon,
    this.isLoading = false,
  });

  @override
  Widget build(BuildContext context) {
    Color bg;
    Color fg;
    BorderSide border;

    switch (variant) {
      case OfpayButtonVariant.primary:
        bg = OfpayColors.fg;
        fg = OfpayColors.white;
        border = BorderSide.none;
        break;
      case OfpayButtonVariant.secondary:
        bg = OfpayColors.mutedBg;
        fg = OfpayColors.fg;
        border = BorderSide.none;
        break;
      case OfpayButtonVariant.outline:
        bg = OfpayColors.white;
        fg = OfpayColors.fg;
        border = const BorderSide(color: OfpayColors.border, width: 1);
        break;
      case OfpayButtonVariant.ghost:
        bg = Colors.transparent;
        fg = OfpayColors.fg;
        border = BorderSide.none;
        break;
      case OfpayButtonVariant.destructive:
        bg = OfpayColors.white;
        fg = OfpayColors.redFg;
        border = const BorderSide(color: OfpayColors.border, width: 1);
        break;
    }

    if (onPressed == null) {
      bg = bg.withOpacity(0.5);
      fg = fg.withOpacity(0.5);
    }

    final buttonStyle = ElevatedButton.styleFrom(
      backgroundColor: bg,
      foregroundColor: fg,
      disabledBackgroundColor: bg.withOpacity(0.4),
      disabledForegroundColor: fg.withOpacity(0.4),
      elevation: 0,
      shadowColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(OfpayRadius.base),
        side: border,
      ),
      padding: EdgeInsets.symmetric(
        horizontal: isFullWidth ? 16 : 14,
        vertical: isFullWidth ? 12 : 8,
      ),
      minimumSize: isFullWidth ? const Size.fromHeight(42) : Size.zero,
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
    );

    Widget content = isLoading
        ? SizedBox(
            height: 16,
            width: 16,
            child: CircularProgressIndicator(
              strokeWidth: 2,
              valueColor: AlwaysStoppedAnimation<Color>(fg),
            ),
          )
        : Row(
            mainAxisSize: isFullWidth ? MainAxisSize.max : MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              if (icon != null) ...[
                icon!,
                const SizedBox(width: 6),
              ],
              Text(
                text,
                style: TextStyle(
                  color: fg,
                  fontSize: 13,
                  fontWeight: FontWeight.w600,
                  letterSpacing: -0.1,
                ),
              ),
            ],
          );

    return isFullWidth
        ? SizedBox(
            width: double.infinity,
            child: ElevatedButton(
              onPressed: isLoading ? null : onPressed,
              style: buttonStyle,
              child: content,
            ),
          )
        : ElevatedButton(
            onPressed: isLoading ? null : onPressed,
            style: buttonStyle,
            child: content,
          );
  }
}
