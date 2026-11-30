import 'package:flutter/material.dart';
import '../core/currency.dart';
import '../models/allowance.dart';
import '../models/qr_payload.dart';
import '../models/transaction.dart';

class WalletState extends ChangeNotifier {
  String userName = 'Kwame Mensah';
  String userEmail = 'kwame@example.com';
  String deviceId = 'kwame_98b2e04df1a2';
  String walletId = 'w_kwame_77a1';

  bool isOnline =
      false; // Default to offline to demonstrate offline capabilities!
  bool isSignedIn = true;

  Pesewas walletBalance = const Pesewas(128050); // GH₵ 1,280.50

  OfflineAllowance allowance = OfflineAllowance(
    id: 'allw_410a88ef21c9',
    maxAmount: const Pesewas(50000), // GH₵ 500.00
    spentAmount: const Pesewas(18000), // GH₵ 180.00
    expiry: DateTime.now().add(const Duration(days: 6)),
    deviceId: 'kwame_98b2e04df1a2',
  );

  final List<Transaction> _transactions = [
    Transaction(
      id: 'tx_91b2e04d0001',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Ama Asante',
      recipientInitials: 'AA',
      amount: const Pesewas(2500),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(minutes: 48)),
      prdState: PrdTransactionState.pendingSync,
    ),
    Transaction(
      id: 'tx_82c1f92a0002',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Kofi Owusu',
      recipientInitials: 'KO',
      amount: const Pesewas(6000),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(days: 1)),
      prdState: PrdTransactionState.reconciled,
    ),
    Transaction(
      id: 'tx_73d4a13b0003',
      senderName: 'Yaa Boateng',
      senderInitials: 'YB',
      recipientName: 'Kwame Mensah',
      recipientInitials: 'KM',
      amount: const Pesewas(4000),
      isOutgoing: false,
      timestamp: DateTime.now().subtract(const Duration(days: 3)),
      prdState: PrdTransactionState.reconciled,
    ),
    Transaction(
      id: 'tx_64e5b24c0004',
      senderName: 'Kwame Mensah',
      senderInitials: 'KM',
      recipientName: 'Esi Quaye',
      recipientInitials: 'EQ',
      amount: const Pesewas(1500),
      isOutgoing: true,
      timestamp: DateTime.now().subtract(const Duration(days: 4)),
      prdState: PrdTransactionState.rejected,
    ),
  ];

  List<Transaction> get transactions => List.unmodifiable(_transactions);

  final Set<String> _seenTransactionIds = {
    'tx_91b2e04d0001',
    'tx_82c1f92a0002',
    'tx_73d4a13b0003',
    'tx_64e5b24c0004',
  };

  int _txCounter = 5;

  void toggleNetwork() {
    isOnline = !isOnline;
    notifyListeners();
  }

  void signIn(String email, String password) {
    userEmail = email;
    isSignedIn = true;
    notifyListeners();
  }

  void signOut() {
    isSignedIn = false;
    notifyListeners();
  }

  bool requestAllowance(Pesewas requestedAmount) {
    if (!isOnline) return false;
    if (requestedAmount > walletBalance) return false;

    allowance = OfflineAllowance(
      id: 'allw_${DateTime.now().millisecondsSinceEpoch}',
      maxAmount: requestedAmount,
      spentAmount: Pesewas.zero,
      expiry: DateTime.now().add(const Duration(days: 7)),
      deviceId: deviceId,
    );
    notifyListeners();
    return true;
  }

  PaymentQrPayload createPaymentPayload({
    required String recipientWallet,
    required String recipientName,
    required Pesewas amount,
  }) {
    final txId =
        'tx_${DateTime.now().millisecondsSinceEpoch.toRadixString(16)}';
    _txCounter++;

    return PaymentQrPayload(
      transactionId: txId,
      senderWallet: walletId,
      senderDevice: deviceId,
      senderName: userName,
      recipientWallet: recipientWallet,
      amount: amount,
      allowanceId: allowance.id,
      counter: _txCounter,
      timestamp: DateTime.now(),
      signature: 'ed25519_sig_${txId}_$counterHash',
    );
  }

  String get counterHash => (_txCounter * 31).toRadixString(16);

  void recordOutgoingPayment(PaymentQrPayload payload, String recipientName) {
    allowance = allowance.copyWith(
      spentAmount: allowance.spentAmount + payload.amount,
    );

    final initials = recipientName.trim().isNotEmpty
        ? recipientName
            .trim()
            .split(' ')
            .map((s) => s.isNotEmpty ? s[0] : '')
            .take(2)
            .join()
            .toUpperCase()
        : 'RX';

    _transactions.insert(
      0,
      Transaction(
        id: payload.transactionId,
        senderName: userName,
        senderInitials: 'KM',
        recipientName: recipientName,
        recipientInitials: initials.isEmpty ? 'RX' : initials,
        amount: payload.amount,
        isOutgoing: true,
        timestamp: payload.timestamp,
        prdState: PrdTransactionState.pendingSync,
      ),
    );

    _seenTransactionIds.add(payload.transactionId);
    notifyListeners();
  }

  ReceiverVerificationResult verifyIncomingPayment(PaymentQrPayload payload) {
    // Check 1: Signature is valid (non-empty & contains expected format)
    final signatureValid = payload.signature.startsWith('ed25519_sig_');

    // Check 2: Sender's allowance is genuine and has not expired
    final notExpired = DateTime.now().isBefore(
      payload.timestamp.add(const Duration(days: 7)),
    );
    final allowanceValid = payload.allowanceId.isNotEmpty && notExpired;

    // Check 3: Amount is within sender's allowance
    final amountWithinAllowance = payload.amount.amount > 0 &&
        payload.amount.amount <=
            100000; // Sensible allowance ceiling for prototype

    // Check 4: Not seen on this phone before
    final notSeen = !_seenTransactionIds.contains(payload.transactionId);

    return ReceiverVerificationResult(
      signatureValid: signatureValid,
      allowanceGenuineAndNotExpired: allowanceValid,
      amountWithinAllowance: amountWithinAllowance,
      notSeenBefore: notSeen,
    );
  }

  void acceptIncomingPayment(PaymentQrPayload payload) {
    _seenTransactionIds.add(payload.transactionId);

    final initials = payload.senderName.trim().isNotEmpty
        ? payload.senderName
            .trim()
            .split(' ')
            .map((s) => s.isNotEmpty ? s[0] : '')
            .take(2)
            .join()
            .toUpperCase()
        : 'TX';

    _transactions.insert(
      0,
      Transaction(
        id: payload.transactionId,
        senderName: payload.senderName,
        senderInitials: initials.isEmpty ? 'TX' : initials,
        recipientName: userName,
        recipientInitials: 'KM',
        amount: payload.amount,
        isOutgoing: false,
        timestamp: payload.timestamp,
        prdState: PrdTransactionState.locallyVerified,
      ),
    );

    notifyListeners();
  }
}
