import 'package:shared_preferences/shared_preferences.dart';

import '../core/api_client.dart';
import '../models/api_models.dart';

/// Stores the auth token persistently using shared_preferences.
class TokenStorage {
  static const _tokenKey = 'ofpay_auth_token';
  static const _userIdKey = 'ofpay_user_id';
  static const _walletIdKey = 'ofpay_wallet_id';

  SharedPreferences? _prefs;

  Future<void> init() async {
    _prefs = await SharedPreferences.getInstance();
  }

  String? get token => _prefs?.getString(_tokenKey);

  String? get userId => _prefs?.getString(_userIdKey);

  String? get walletId => _prefs?.getString(_walletIdKey);

  Future<void> save(String token, String userId, String walletId) async {
    await _prefs?.setString(_tokenKey, token);
    await _prefs?.setString(_userIdKey, userId);
    await _prefs?.setString(_walletIdKey, walletId);
  }

  Future<void> clear() async {
    await _prefs?.remove(_tokenKey);
    await _prefs?.remove(_userIdKey);
    await _prefs?.remove(_walletIdKey);
  }

  bool get isSignedIn => token != null && token!.isNotEmpty;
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

  /// Restore the auth token from persistent storage (e.g. on app start).
  Future<bool> restoreSession() async {
    await storage.init();
    if (storage.isSignedIn) {
      client.setAuthToken(storage.token);
      return true;
    }
    return false;
  }
}
