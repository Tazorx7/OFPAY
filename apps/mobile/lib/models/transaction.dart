import 'package:flutter/material.dart';
import '../core/currency.dart';
import '../core/theme.dart';

enum PrdTransactionState {
  created,
  locallyVerified,
  pendingSync,
  serverValidation,
  blockchainSubmission,
  reconciled,
  rejected,
  conflict,
  expired,
  reviewRequired,
}

enum UiTransactionStatus {
  pending,
  confirmed,
  rejected,
  conflict,
  expired,
  underReview,
}

class Transaction {
  final String id;
  final String senderName;
  final String senderInitials;
  final String recipientName;
  final String recipientInitials;
  final Pesewas amount;
  final bool isOutgoing;
  final DateTime timestamp;
  final PrdTransactionState prdState;

  const Transaction({
    required this.id,
    required this.senderName,
    required this.senderInitials,
    required this.recipientName,
    required this.recipientInitials,
    required this.amount,
    required this.isOutgoing,
    required this.timestamp,
    required this.prdState,
  });

  Transaction copyWith({PrdTransactionState? prdState}) {
    return Transaction(
      id: id,
      senderName: senderName,
      senderInitials: senderInitials,
      recipientName: recipientName,
      recipientInitials: recipientInitials,
      amount: amount,
      isOutgoing: isOutgoing,
      timestamp: timestamp,
      prdState: prdState ?? this.prdState,
    );
  }

  UiTransactionStatus get uiStatus {
    switch (prdState) {
      case PrdTransactionState.created:
      case PrdTransactionState.locallyVerified:
      case PrdTransactionState.pendingSync:
      case PrdTransactionState.serverValidation:
      case PrdTransactionState.blockchainSubmission:
        return UiTransactionStatus.pending;
      case PrdTransactionState.reconciled:
        return UiTransactionStatus.confirmed;
      case PrdTransactionState.rejected:
        return UiTransactionStatus.rejected;
      case PrdTransactionState.conflict:
        return UiTransactionStatus.conflict;
      case PrdTransactionState.expired:
        return UiTransactionStatus.expired;
      case PrdTransactionState.reviewRequired:
        return UiTransactionStatus.underReview;
    }
  }

  String get uiStatusLabel {
    switch (uiStatus) {
      case UiTransactionStatus.pending:
        return 'Pending';
      case UiTransactionStatus.confirmed:
        return 'Confirmed';
      case UiTransactionStatus.rejected:
        return 'Rejected';
      case UiTransactionStatus.conflict:
        return 'Conflict';
      case UiTransactionStatus.expired:
        return 'Expired';
      case UiTransactionStatus.underReview:
        return 'Under review';
    }
  }

  Color get badgeFg {
    switch (uiStatus) {
      case UiTransactionStatus.confirmed:
        return OfpayColors.greenFg;
      case UiTransactionStatus.pending:
        return OfpayColors.amberFg;
      case UiTransactionStatus.rejected:
      case UiTransactionStatus.conflict:
        return OfpayColors.redFg;
      case UiTransactionStatus.expired:
      case UiTransactionStatus.underReview:
        return OfpayColors.muted;
    }
  }

  Color get badgeBg {
    switch (uiStatus) {
      case UiTransactionStatus.confirmed:
        return OfpayColors.greenBg;
      case UiTransactionStatus.pending:
        return OfpayColors.amberBg;
      case UiTransactionStatus.rejected:
      case UiTransactionStatus.conflict:
        return OfpayColors.redBg;
      case UiTransactionStatus.expired:
      case UiTransactionStatus.underReview:
        return OfpayColors.white;
    }
  }

  Color get badgeBorder {
    switch (uiStatus) {
      case UiTransactionStatus.confirmed:
        return OfpayColors.greenBd;
      case UiTransactionStatus.pending:
        return OfpayColors.amberBd;
      case UiTransactionStatus.rejected:
      case UiTransactionStatus.conflict:
        return OfpayColors.redBd;
      case UiTransactionStatus.expired:
      case UiTransactionStatus.underReview:
        return OfpayColors.border;
    }
  }

  String get displayCounterparty => isOutgoing ? recipientName : senderName;
  String get displayInitials => isOutgoing ? recipientInitials : senderInitials;
  String get formattedSignedAmount {
    final prefix = isOutgoing ? '-' : '+';
    return '$prefix${amount.formatGhs()}';
  }
}

/// Maps a server transaction status to its local PRD display state.
PrdTransactionState prdStateFromStatus(String status) {
  switch (status) {
    case 'RECONCILED':
      return PrdTransactionState.reconciled;
    case 'REJECTED':
      return PrdTransactionState.rejected;
    case 'CONFLICT':
      return PrdTransactionState.conflict;
    case 'EXPIRED':
      return PrdTransactionState.expired;
    case 'REVIEW_REQUIRED':
      return PrdTransactionState.reviewRequired;
    case 'BLOCKCHAIN_SUBMISSION':
      return PrdTransactionState.blockchainSubmission;
    default:
      return PrdTransactionState.pendingSync;
  }
}
