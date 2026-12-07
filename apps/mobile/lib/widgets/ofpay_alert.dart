import 'package:flutter/material.dart';
import '../core/theme.dart';

enum OfpayAlertVariant {
  defaultAlert,
  ok,
  bad,
}

class OfpayAlert extends StatelessWidget {
  final String title;
  final String? body;
  final Widget? icon;
  final OfpayAlertVariant variant;

  const OfpayAlert({
    super.key,
    required this.title,
    this.body,
    this.icon,
    this.variant = OfpayAlertVariant.defaultAlert,
  });

  @override
  Widget build(BuildContext context) {
    Color bg;
    Color fg;
    Color bd;

    switch (variant) {
      case OfpayAlertVariant.ok:
        bg = OfpayColors.greenBg;
        fg = OfpayColors.greenFg;
        bd = OfpayColors.greenBd;
        break;
      case OfpayAlertVariant.bad:
        bg = OfpayColors.redBg;
        fg = OfpayColors.redFg;
        bd = OfpayColors.redBd;
        break;
      case OfpayAlertVariant.defaultAlert:
        bg = OfpayColors.white;
        fg = OfpayColors.fg;
        bd = OfpayColors.border;
        break;
    }

    return Container(
      width: double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: bg,
        borderRadius: BorderRadius.circular(OfpayRadius.base),
        border: Border.all(color: bd, width: 0.8),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (icon != null) ...[
            Padding(
              padding: const EdgeInsets.only(top: 1, right: 8),
              child: IconTheme(
                data: IconThemeData(color: fg, size: 14),
                child: icon!,
              ),
            ),
          ],
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  title,
                  style: TextStyle(
                    color: fg,
                    fontSize: 11.5,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (body != null && body!.isNotEmpty) ...[
                  const SizedBox(height: 2),
                  Text(
                    body!,
                    style: TextStyle(
                      color: variant == OfpayAlertVariant.defaultAlert
                          ? OfpayColors.muted
                          : fg,
                      fontSize: 10.5,
                      height: 1.25,
                    ),
                  ),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }
}
