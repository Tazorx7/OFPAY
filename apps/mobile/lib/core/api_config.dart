import 'dart:io';

import 'package:flutter/foundation.dart' show kReleaseMode;

/// Configuration for the OFPAY backend REST API.
///
/// Release builds require an HTTPS base URL supplied at compile time via
/// `--dart-define=OFPAY_API_BASE_URL=https://...`. Debug builds default to the
/// local backend (`10.0.2.2` on the Android emulator, `127.0.0.1` elsewhere)
/// and may use plain HTTP only for those loopback hosts.
class ApiConfig {
  static const String _configuredBaseUrl =
      String.fromEnvironment('OFPAY_API_BASE_URL');

  /// Base URL of the API.
  static String get baseUrl {
    if (_configuredBaseUrl.isNotEmpty) {
      return validateBaseUrl(
        _configuredBaseUrl,
        allowCleartextLoopback: !kReleaseMode,
      );
    }
    if (kReleaseMode) {
      throw StateError(
        'OFPAY_API_BASE_URL must be set to an https:// URL for release builds',
      );
    }
    // On the Android emulator, localhost is 10.0.2.2.
    var localUrl = 'http://127.0.0.1:8080';
    if (Platform.isAndroid) {
      localUrl = 'http://10.0.2.2:8080';
    }
    return validateBaseUrl(localUrl, allowCleartextLoopback: true);
  }

  /// Validates [value] as an absolute API base URL.
  ///
  /// HTTPS is always accepted. Plain HTTP is accepted only for loopback /
  /// emulator hosts and only when [allowCleartextLoopback] is true (debug
  /// builds); release builds can never be pointed at cleartext HTTP.
  static String validateBaseUrl(
    String value, {
    bool allowCleartextLoopback = false,
  }) {
    final uri = Uri.tryParse(value);
    if (uri == null ||
        !uri.hasScheme ||
        uri.host.isEmpty ||
        (uri.scheme != 'http' && uri.scheme != 'https')) {
      throw StateError('Invalid OFPAY_API_BASE_URL: $value');
    }
    if (uri.scheme == 'https') return value;
    if (allowCleartextLoopback && _isLoopbackHost(uri.host)) return value;
    throw StateError(
      'OFPAY_API_BASE_URL must use https:// '
      '(plain HTTP is allowed only for local development hosts): $value',
    );
  }

  static bool _isLoopbackHost(String host) {
    const allowed = {'localhost', '127.0.0.1', '::1', '10.0.2.2'};
    return allowed.contains(host.toLowerCase());
  }

  /// Default timeout for API requests, in seconds.
  static const int defaultTimeoutSeconds = 30;
}
