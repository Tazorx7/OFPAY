import 'package:flutter/material.dart';

class OfpayColors {
  static const Color bgPage = Color(0xFFFAFAFA);
  static const Color fg = Color(0xFF171717);
  static const Color muted = Color(0xFF737373);
  static const Color mutedBg = Color(0xFFF5F5F5);
  static const Color border = Color(0xFFE5E5E5);
  static const Color track = Color(0xFFCFCFCF);
  static const Color white = Colors.white;

  // Status colors
  static const Color greenFg = Color(0xFF166534);
  static const Color greenBg = Color(0xFFF0FDF4);
  static const Color greenBd = Color(0xFFBBF7D0);

  static const Color amberFg = Color(0xFF92400E);
  static const Color amberBg = Color(0xFFFFFBEB);
  static const Color amberBd = Color(0xFFFDE68A);

  static const Color redFg = Color(0xFFDC2626);
  static const Color redBg = Color(0xFFFEF2F2);
  static const Color redBd = Color(0xFFFECACA);
}

class OfpayRadius {
  static const double base = 10.0; // 0.625rem
  static const double small = 6.0;
  static const double card = 12.0;
  static const double phone = 24.0;
}

class OfpayTheme {
  static ThemeData get lightTheme {
    return ThemeData(
      useMaterial3: true,
      brightness: Brightness.light,
      scaffoldBackgroundColor: OfpayColors.bgPage,
      colorScheme: const ColorScheme.light(
        surface: OfpayColors.bgPage,
        onSurface: OfpayColors.fg,
        primary: OfpayColors.fg,
        onPrimary: OfpayColors.white,
        secondary: OfpayColors.mutedBg,
        onSecondary: OfpayColors.fg,
        error: OfpayColors.redFg,
        onError: OfpayColors.white,
        outline: OfpayColors.border,
      ),
      fontFamily: 'sans-serif',
      textTheme: const TextTheme(
        headlineMedium: TextStyle(
          color: OfpayColors.fg,
          fontWeight: FontWeight.bold,
          fontSize: 22,
          letterSpacing: -0.4,
        ),
        titleLarge: TextStyle(
          color: OfpayColors.fg,
          fontWeight: FontWeight.w600,
          fontSize: 18,
          letterSpacing: -0.2,
        ),
        titleMedium: TextStyle(
          color: OfpayColors.fg,
          fontWeight: FontWeight.w600,
          fontSize: 15,
        ),
        bodyLarge: TextStyle(
          color: OfpayColors.fg,
          fontSize: 14,
        ),
        bodyMedium: TextStyle(
          color: OfpayColors.fg,
          fontSize: 13,
        ),
        bodySmall: TextStyle(
          color: OfpayColors.muted,
          fontSize: 11,
        ),
        labelSmall: TextStyle(
          color: OfpayColors.muted,
          fontSize: 10,
          fontWeight: FontWeight.w500,
        ),
      ),
      dividerTheme: const DividerThemeData(
        color: OfpayColors.border,
        thickness: 0.8,
        space: 1,
      ),
    );
  }
}
