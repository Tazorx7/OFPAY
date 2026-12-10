import 'dart:convert';
import 'dart:io';

import 'package:http/http.dart' as http;

import '../core/api_config.dart';

/// Errors returned by the API client.
class ApiException implements Exception {
  final int? statusCode;
  final String code;
  final String message;
  final Map<String, dynamic>? details;

  ApiException({
    this.statusCode,
    required this.code,
    required this.message,
    this.details,
  });

  @override
  String toString() {
    return 'ApiException(statusCode: $statusCode, code: $code, message: $message)';
  }
}

/// Thrown when there is no network connectivity.
class NetworkException implements Exception {
  final String message;
  NetworkException(this.message);
  @override
  String toString() => 'NetworkException: $message';
}

/// Parses the OFPAY response envelope:
///   { "data": { }, "meta": { "request_id": "uuid", "server_time": "…Z" } }
///   { "error": { "code": "…", "message": "…", "details": { } },
///     "meta": { "request_id": "uuid", "server_time": "…Z" } }
class ApiResponse<T> {
  final T data;
  final String requestId;
  final DateTime serverTime;

  ApiResponse({
    required this.data,
    required this.requestId,
    required this.serverTime,
  });
}

/// HTTP client for the OFPAY backend REST API.
///
/// Handles:
///   - Base URL and default headers
///   - Bearer auth token injection
///   - Envelope parsing (data vs error)
///   - Error code mapping to [ApiException]
///   - Network error mapping to [NetworkException]
class ApiClient {
  final http.Client _client;
  final String baseUrl;
  final Duration _timeout;

  String? _authToken;

  /// Called with `meta.server_time` from every response, success or error.
  ///
  /// The app wires this to `WalletState.recordServerTime` so the server clock
  /// is persisted for offline verification (A4).
  void Function(DateTime serverTime)? onServerTime;

  ApiClient({
    http.Client? client,
    String? baseUrl,
    Duration? timeout,
  })  : _client = client ?? http.Client(),
        baseUrl = baseUrl ?? ApiConfig.baseUrl,
        _timeout = timeout ?? const Duration(seconds: 30);

  /// Sets the bearer auth token. Call after successful login/register.
  void setAuthToken(String? token) {
    _authToken = token;
  }

  /// Clears the auth token (logout).
  void clearAuthToken() {
    _authToken = null;
  }

  /// Returns the current auth token, if any.
  String? get authToken => _authToken;

  Map<String, String> _headers({bool jsonBody = true}) {
    final headers = <String, String>{
      'Accept': 'application/json',
      if (jsonBody) 'Content-Type': 'application/json',
    };
    if (_authToken != null) {
      headers['Authorization'] = 'Bearer $_authToken';
    }
    return headers;
  }

  Uri _url(String path) => Uri.parse('$baseUrl$path');

  /// Performs a GET request and returns the parsed [data] field of the envelope.
  Future<T> get<T>(
      String path, T Function(Map<String, dynamic>) fromJson) async {
    return _request<T>(
      'GET',
      path,
      null,
      (json) => fromJson(json),
    );
  }

  /// Performs a POST request with a JSON body and returns the parsed [data] field.
  Future<T> post<T>(
    String path,
    Map<String, dynamic> body,
    T Function(Map<String, dynamic>) fromJson, {
    Map<String, String>? extraHeaders,
  }) async {
    return _request<T>(
      'POST',
      path,
      body,
      (json) => fromJson(json),
      extraHeaders: extraHeaders,
    );
  }

  Future<T> _request<T>(
    String method,
    String path,
    Map<String, dynamic>? body,
    T Function(Map<String, dynamic>) parser, {
    Map<String, String>? extraHeaders,
  }) async {
    final uri = _url(path);
    final headers = _headers(jsonBody: body != null)
      ..addAll(extraHeaders ?? {});

    http.BaseRequest request;
    if (method == 'GET') {
      request = http.Request(method, uri);
    } else {
      request = http.Request(method, uri)..body = jsonEncode(body);
    }
    request.headers.addAll(headers);

    try {
      final streamedResponse = await _client.send(request).timeout(_timeout);
      final response = await http.Response.fromStream(streamedResponse);
      final result = _parseResponse(response, parser);
      return result;
    } on SocketException {
      throw NetworkException('Unable to connect to the backend at $baseUrl');
    } on HttpException {
      throw NetworkException('HTTP error communicating with the backend');
    } on FormatException {
      throw NetworkException('Invalid response from the backend');
    } on ApiException {
      rethrow;
    } catch (e) {
      throw NetworkException('Unexpected error: $e');
    }
  }

  T _parseResponse<T>(
      http.Response response, T Function(Map<String, dynamic>) parser) {
    if (response.body.isEmpty) {
      throw ApiException(
        statusCode: response.statusCode,
        code: 'INTERNAL',
        message: 'Empty response from server',
      );
    }

    Map<String, dynamic> json;
    try {
      json = jsonDecode(response.body) as Map<String, dynamic>;
    } on FormatException {
      throw ApiException(
        statusCode: response.statusCode,
        code: 'PAYLOAD_MALFORMED',
        message: 'Invalid JSON in response',
      );
    }

    // `meta.server_time` is present on success, error and idempotent replay
    // responses; record it before branching so failures advance the clock too.
    final meta = json['meta'];
    if (meta is Map<String, dynamic>) {
      final raw = meta['server_time'];
      if (raw is String) {
        final serverTime = DateTime.tryParse(raw);
        if (serverTime != null) onServerTime?.call(serverTime);
      }
    }

    // Error envelope
    if (json.containsKey('error')) {
      final error = json['error'] as Map<String, dynamic>?;
      throw ApiException(
        statusCode: response.statusCode,
        code: error?['code'] ?? 'UNKNOWN_ERROR',
        message: error?['message'] ?? 'An error occurred',
        details: error?['details'] as Map<String, dynamic>?,
      );
    }

    // Success envelope
    final data = json['data'];
    if (data == null) {
      throw ApiException(
        statusCode: response.statusCode,
        code: 'INTERNAL',
        message: 'Missing data in response',
      );
    }

    return parser(data as Map<String, dynamic>);
  }
}
