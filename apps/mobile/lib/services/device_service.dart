import '../core/api_client.dart';
import '../models/api_models.dart';

/// Device-related API operations: challenge, registration, rotation.
class DeviceService {
  final ApiClient client;

  DeviceService({required this.client});

  /// Get a one-time nonce for proof-of-possession during device enrolment.
  Future<ChallengeResponse> getChallenge() async {
    return client.get<ChallengeResponse>(
      '/devices/challenge',
      (json) => ChallengeResponse.fromJson(json),
    );
  }

  /// Register a device public key with signed proof of possession.
  Future<DeviceResponse> registerDevice({
    required String deviceId,
    required String keyId,
    required String publicKeyB64,
    required String proofB64,
  }) async {
    return client.post<DeviceResponse>(
      '/devices',
      DeviceRegisterRequest(
        deviceId: deviceId,
        keyId: keyId,
        publicKeyB64: publicKeyB64,
        proofB64: proofB64,
      ).toJson(),
      (json) => DeviceResponse.fromJson(json),
    );
  }

  /// Fetch another device's public key by `key_id`.
  ///
  /// This is how a receiver obtains a sender's key it has never met, so it can
  /// verify the payment offline afterwards. Throws [ApiException] with status
  /// 404 when the key is unknown.
  Future<DeviceKeyResponse> getDeviceKey(String keyId) async {
    return client.get<DeviceKeyResponse>(
      '/devices/keys/$keyId',
      (json) => DeviceKeyResponse.fromJson(json),
    );
  }
}
