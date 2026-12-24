import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../core/api_client.dart';
import '../models/api_models.dart';

/// Stores the auth token and ids in platform secure storage
/// (Android Keystore / iOS Keychain-backed), never in SQLite or logs.
///
/// Older builds kept these values in plaintext `SharedPreferences`. [init]
/// migrates them once into secure storage and removes the plaintext copy.
class TokenStorage {
  TokenStorage({FlutterSecureStorage? storage})
      : _storage = storage ?? const FlutterSecureStorage();

  static const _tokenKey = 'ofpay_auth_token';
  static const _userIdKey = 'ofpay_user_id';
  static const _walletIdKey = 'ofpay_wallet_id';

  final FlutterSecureStorage _storage;

  String? _token;
  String? _userId;
  String? _walletId;

  Future<void> init() async {
    _token = await _storage.read(key: _tokenKey);
    _userId = await _storage.read(key: _userIdKey);
    _walletId = await _storage.read(key: _walletIdKey);

    // One-time migration from the legacy plaintext store.
    final prefs = await SharedPreferences.getInstance();
    final hasLegacy = prefs.containsKey(_tokenKey) ||
        prefs.containsKey(_userIdKey) ||
        prefs.containsKey(_walletIdKey);
    if (!hasLegacy) return;
    if (_token == null || _token!.isEmpty) {
      final legacyToken = prefs.getString(_tokenKey);
      if (legacyToken != null && legacyToken.isNotEmpty) {
        await save(
          legacyToken,
          prefs.getString(_userIdKey) ?? '',
          prefs.getString(_walletIdKey) ?? '',
        );
      }
    }
    await prefs.remove(_tokenKey);
    await prefs.remove(_userIdKey);
    await prefs.remove(_walletIdKey);
  }

  String? get token => _token;

  String? get userId => _userId;

  String? get walletId => _walletId;

  Future<void> save(String token, String userId, String walletId) async {
    await _storage.write(key: _tokenKey, value: token);
    await _storage.write(key: _userIdKey, value: userId);
    await _storage.write(key: _walletIdKey, value: walletId);
    _token = token;
    _userId = userId;
    _walletId = walletId;
  }

  Future<void> clear() async {
    await _storage.delete(key: _tokenKey);
    await _storage.delete(key: _userIdKey);
    await _storage.delete(key: _walletIdKey);
    _token = null;
    _userId = null;
    _walletId = null;
  }

  bool get isSignedIn => _token != null && _token!.isNotEmpty;
}

/// Authentication service: register, login, logout.
class AuthService {
  final ApiClient client;
  final TokenStorage storage;

  AuthService({
    required this.client,
    required this.storage,
  });

  /// Register a new user and simulated wallet.
  Future<AuthResponse> register({
    required String phoneE164,
    required String password,
    String? displayName,
  }) async {
    final response = await client.post<AuthResponse>(
      '/auth/register',
      RegisterRequest(
        phoneE164: phoneE164,
        password: password,
        displayName: displayName,
      ).toJson(),
      (json) => AuthResponse.fromJson(json),
    );
    await storage.save(response.token, response.userId, response.walletId);
    client.setAuthToken(response.token);
    return response;
  }

  /// Log in an existing user.
  Future<AuthResponse> login({
    required String phoneE164,
    required String password,
  }) async {
    final response = await client.post<AuthResponse>(
      '/auth/login',
      LoginRequest(phoneE164: phoneE164, password: password).toJson(),
      (json) => AuthResponse.fromJson(json),
    );
    await storage.save(response.token, response.userId, response.walletId);
    client.setAuthToken(response.token);
    return response;
  }

  /// Log out: clear local token and client auth header.
  Future<void> logout() async {
    await storage.clear();
    client.clearAuthToken();
  }

  /// Restore the auth token from secure storage (e.g. on app start).
  Future<bool> restoreSession() async {
    await storage.init();
    if (storage.isSignedIn) {
      client.setAuthToken(storage.token);
      return true;
    }
    client.clearAuthToken();
    return false;
  }
}
