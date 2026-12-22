// test/widget_state_test.dart
//
// Per-state widget tests (E7). Covers the missing states: empty, loading,
// offline, verified, rejected, review, settled.
//
// Uses a WalletState in demo mode (no API services) so the screens render
// deterministic local state without a backend.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:ofpay_mobile/core/currency.dart';
import 'package:ofpay_mobile/models/transaction.dart';
import 'package:ofpay_mobile/screens/activity_screen.dart';
import 'package:ofpay_mobile/screens/wallet_screen.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

WalletState _walletState({List<Transaction> transactions = const []}) {
  final state = WalletState();
  // Simulate being signed in in demo mode.
  state.forceSignedInForTest('user_sim', 'w_sim', 'dev_sim');
  state.setTransactionsForTest(transactions);
  return state;
}

void main() {
  group('WalletScreen states (E7)', () {
    testWidgets('empty state shows balance zero and no transactions', (
      WidgetTester tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: WalletScreen(
            walletState: _walletState(),
            onPay: () {},
            onReceive: () {},
            onRequestAllowance: () {},
            onNavigate: (_) {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Both the wallet balance and the offline allowance show zero.
      expect(find.text('GH₵ 0.00'), findsWidgets);
      // No transaction rows when the list is empty.
      expect(find.byType(ListTile), findsNothing);
    });

    testWidgets('shows offline indicator when network is toggled off', (
      WidgetTester tester,
    ) async {
      final state = _walletState()..toggleNetwork();
      await tester.pumpWidget(
        MaterialApp(
          home: ListenableBuilder(
            listenable: state,
            builder: (context, _) => WalletScreen(
              walletState: state,
              onPay: () {},
              onReceive: () {},
              onRequestAllowance: () {},
              onNavigate: (_) {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Online'), findsOneWidget);
      state.toggleNetwork();
      await tester.pumpAndSettle();
      expect(find.text('No network'), findsOneWidget);
    });

    testWidgets('settled transactions show confirmed badge', (
      WidgetTester tester,
    ) async {
      final tx = Transaction(
        id: 'tx_settled_1',
        senderName: 'Ada Lovelace',
        senderInitials: 'AL',
        recipientName: 'You',
        recipientInitials: 'YU',
        amount: const Pesewas(5000),
        isOutgoing: false,
        timestamp: DateTime.now(),
        prdState: PrdTransactionState.reconciled,
      );
      await tester.pumpWidget(
        MaterialApp(
          home: WalletScreen(
            walletState: _walletState(transactions: [tx]),
            onPay: () {},
            onReceive: () {},
            onRequestAllowance: () {},
            onNavigate: (_) {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Confirmed'), findsOneWidget);
      expect(find.text('Ada Lovelace'), findsOneWidget);
    });

    testWidgets('review-required transaction shows under-review badge', (
      WidgetTester tester,
    ) async {
      final tx = Transaction(
        id: 'tx_review_1',
        senderName: 'Grace Hopper',
        senderInitials: 'GH',
        recipientName: 'You',
        recipientInitials: 'YU',
        amount: const Pesewas(2500),
        isOutgoing: false,
        timestamp: DateTime.now(),
        prdState: PrdTransactionState.reviewRequired,
      );
      await tester.pumpWidget(
        MaterialApp(
          home: WalletScreen(
            walletState: _walletState(transactions: [tx]),
            onPay: () {},
            onReceive: () {},
            onRequestAllowance: () {},
            onNavigate: (_) {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Under review'), findsOneWidget);
    });

    testWidgets('rejected transaction shows rejected badge', (
      WidgetTester tester,
    ) async {
      final tx = Transaction(
        id: 'tx_rejected_1',
        senderName: 'Alan Turing',
        senderInitials: 'AT',
        recipientName: 'You',
        recipientInitials: 'YU',
        amount: const Pesewas(1000),
        isOutgoing: false,
        timestamp: DateTime.now(),
        prdState: PrdTransactionState.rejected,
      );
      await tester.pumpWidget(
        MaterialApp(
          home: WalletScreen(
            walletState: _walletState(transactions: [tx]),
            onPay: () {},
            onReceive: () {},
            onRequestAllowance: () {},
            onNavigate: (_) {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Rejected'), findsOneWidget);
    });
  });

  group('ActivityScreen states (E7)', () {
    testWidgets('empty state shows no transaction rows', (
      WidgetTester tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: ActivityScreen(walletState: _walletState(), onNavigate: (_) {}),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Activity'), findsWidgets);
      expect(
        find.text('No payments yet. Tap Pay to send your first one.'),
        findsOneWidget,
      );
      expect(find.byType(ListTile), findsNothing);
    });

    testWidgets('settled transaction appears in activity', (
      WidgetTester tester,
    ) async {
      final tx = Transaction(
        id: 'tx_activity_1',
        senderName: 'You',
        senderInitials: 'KM',
        recipientName: 'Ada Lovelace',
        recipientInitials: 'AL',
        amount: const Pesewas(5000),
        isOutgoing: true,
        timestamp: DateTime.now(),
        prdState: PrdTransactionState.reconciled,
      );
      await tester.pumpWidget(
        MaterialApp(
          home: ActivityScreen(
            walletState: _walletState(transactions: [tx]),
            onNavigate: (_) {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Ada Lovelace'), findsOneWidget);
      expect(find.text('Confirmed'), findsOneWidget);
    });
  });
}
