import 'dart:io';

/// Configuration for the OFPAY backend REST API.
///
/// The backend (services/api) binds to `OFPAY_BIND` (default `127.0.0.1:8080`).
/// On the Android emulator, `10.0.2.2` aliases the host's `127.0.0.1`.
class ApiConfig {
  /// Base URL of the API. Override via environment or runtime config.
  static String get baseUrl {
    // Allow override from a dart define: --dart-define=OFPAY_API_BASE_URL=...
    // ignore: prefer_const_constructors
    final fromEnv = String.fromEnvironment('OFPAY_API_BASE_URL');
    if (fromEnv.isNotEmpty) return fromEnv;

    // On the Android emulator, localhost is 10.0.2.2.
    if (Platform.isAndroid) {
      return 'http://10.0.2.2:8080';
    }
    return 'http://127.0.0.1:8080';
  }

  /// Default timeout for API requests, in seconds.
  static const int defaultTimeoutSeconds = 30;
}
