import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/core/api_config.dart';

void main() {
  group('ApiConfig TLS policy (#13)', () {
    test('accepts https base URLs', () {
      expect(
        ApiConfig.validateBaseUrl('https://api.ofpay.example'),
        'https://api.ofpay.example',
      );
      expect(
        ApiConfig.validateBaseUrl('https://api.ofpay.example:8443/v1'),
        'https://api.ofpay.example:8443/v1',
      );
    });

    test('rejects cleartext remote hosts in every build', () {
      expect(
        () => ApiConfig.validateBaseUrl('http://api.ofpay.example'),
        throwsStateError,
      );
      expect(
        () => ApiConfig.validateBaseUrl(
          'http://api.ofpay.example',
          allowCleartextLoopback: true,
        ),
        throwsStateError,
      );
    });

    test('allows cleartext loopback only when explicitly permitted', () {
      for (final host in ['localhost', '127.0.0.1', '10.0.2.2', '[::1]']) {
        final url = 'http://$host:8080';
        expect(() => ApiConfig.validateBaseUrl(url), throwsStateError);
        expect(
          ApiConfig.validateBaseUrl(url, allowCleartextLoopback: true),
          url,
        );
      }
    });

    test('rejects malformed and unsupported schemes', () {
      for (final value in [
        '',
        'not a url',
        'api.ofpay.example',
        'ftp://api.ofpay.example',
        'https://',
      ]) {
        expect(
          () => ApiConfig.validateBaseUrl(
            value,
            allowCleartextLoopback: true,
          ),
          throwsStateError,
        );
      }
    });

    test('debug default points at a local loopback host', () {
      final uri = Uri.parse(ApiConfig.baseUrl);
      expect(uri.scheme, 'http');
      final host = uri.host;
      expect(
        host == '127.0.0.1' || host == '10.0.2.2',
        isTrue,
      );
    });
  });
}
