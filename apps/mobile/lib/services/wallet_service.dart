import 'package:uuid/uuid.dart';

import '../core/api_client.dart';
import '../models/api_models.dart';

/// Wallet-related API operations: wallet balance, allowances, transactions.
class WalletService {
  final ApiClient client;
  final Uuid _uuid = const Uuid();

  WalletService({required this.client});

  /// Get the caller's wallet details (available/reserved pesewas).
  Future<WalletResponse> getWallet() async {
    return client.get<WalletResponse>(
      '/wallets/me',
      (json) => WalletResponse.fromJson(json),
    );
  }

  /// Get the caller's available/reserved balance.
  Future<WalletResponse> getBalance() async {
    return client.get<WalletResponse>(
      '/wallets/balance',
      (json) => WalletResponse.fromJson(json),
    );
  }

  /// Request a signed offline spending allowance.
  ///
  /// [deviceId] must belong to the caller and be active.
  /// [amountMinor] is the requested amount in pesewas (server caps at 10,000).
  /// [idempotencyKey] lets callers retry the same request without reserving
  /// twice; a UUID v4 is generated when omitted.
  Future<AllowanceResponse> requestAllowance({
    required String deviceId,
    required int amountMinor,
    String? idempotencyKey,
  }) async {
    final key = idempotencyKey ?? _uuid.v4();
    return client.post<AllowanceResponse>(
      '/allowances',
      AllowanceRequest(deviceId: deviceId, amountMinor: amountMinor).toJson(),
      (json) => AllowanceResponse.fromJson(json),
      extraHeaders: {'Idempotency-Key': key},
    );
  }

  /// Get the caller's active, unexpired allowances.
  Future<List<ActiveAllowance>> getActiveAllowances({String? deviceId}) async {
    final path = deviceId != null
        ? '/allowances/active?device_id=$deviceId'
        : '/allowances/active';
    return client.get<List<ActiveAllowance>>(
      path,
      (json) => (json['allowances'] as List)
          .map((a) => ActiveAllowance.fromJson(a as Map<String, dynamic>))
          .toList(),
    );
  }

  /// Synchronise pending transactions with the backend.
  ///
  /// [items] is the list of (tx_id, qr_b64) pairs to submit.
  /// [batchId] must be stable across retries of the same payment; when omitted
  /// a fresh UUID v4 is generated.
  Future<SyncResponse> syncTransactions({
    required List<Map<String, String>> items,
    String? batchId,
  }) async {
    final id = batchId != null && batchId.isNotEmpty ? batchId : _uuid.v4();
    final syncItems = items
        .map((i) => TransactionSyncItem(txId: i['tx_id']!, qrB64: i['qr_b64']!))
        .toList();

    return client.post<SyncResponse>(
      '/transactions/sync',
      TransactionSyncRequest(batchId: id, items: syncItems).toJson(),
      (json) => SyncResponse.fromJson(json),
      // Reusing the batch id as the idempotency key makes a timeout/5xx retry
      // safe: the server replays the batch instead of losing its identity.
      extraHeaders: {'Idempotency-Key': id},
    );
  }

  /// Read-only preflight: verify a payment QR without writing anything.
  Future<VerifyResponse> verifyTransaction({
    required String txId,
    required String qrB64,
  }) async {
    return client.post<VerifyResponse>(
      '/transactions/verify',
      TransactionVerifyRequest(txId: txId, qrB64: qrB64).toJson(),
      (json) => VerifyResponse.fromJson(json),
    );
  }

  /// Get paginated transaction history for the caller.
  ///
  /// [status] optional filter (e.g. 'BLOCKCHAIN_SUBMISSION').
  /// [cursor] optional pagination cursor.
  /// [limit] max items per page (1-100, default 20).
  Future<TransactionsHistoryResponse> getTransactions({
    String? status,
    String? cursor,
    int? limit,
  }) async {
    final query = <String, String>{};
    if (status != null && status.isNotEmpty) query['status'] = status;
    if (cursor != null && cursor.isNotEmpty) query['cursor'] = cursor;
    if (limit != null) query['limit'] = limit.toString();

    final queryString = query.isNotEmpty
        ? '?${query.entries.map((e) => '${e.key}=${e.value}').join('&')}'
        : '';

    return client.get<TransactionsHistoryResponse>(
      '/transactions$queryString',
      (json) => TransactionsHistoryResponse.fromJson(json),
    );
  }

  /// Get full details of a single transaction.
  Future<TransactionDetail> getTransaction(String txId) async {
    return client.get<TransactionDetail>(
      '/transactions/$txId',
      (json) => TransactionDetail.fromJson(json),
    );
  }

  /// Get blockchain/chain status for a transaction.
  Future<BlockchainTransactionResponse> getChainStatus(String txId) async {
    return client.get<BlockchainTransactionResponse>(
      '/blockchain/transaction/$txId',
      (json) => BlockchainTransactionResponse.fromJson(json),
    );
  }

  /// Get the issuer signing keys and the server's chain context.
  ///
  /// `data = { "keys": [ { "key_id", "public_key_b64", "algorithm" } ],
  /// "chain_context": "ofpay-devnet" }`.
  Future<ConfigKeysResponse> getConfigKeys() async {
    return client.get<ConfigKeysResponse>(
      '/config/keys',
      (json) => ConfigKeysResponse.fromJson(json),
    );
  }
}
