import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/screens/receive_screen.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';
import 'package:ofpay_mobile/widgets/ofpay_qr_view.dart';

void main() {
  testWidgets('production build without a signed card shows an error (E12)', (
    WidgetTester tester,
  ) async {
    final state = WalletState();
    state.forceSignedInForTest('user_real', 'w_real', 'dev_real');

    await tester.pumpWidget(
      MaterialApp(
        home: ReceiveScreen(
          walletState: state,
          onScanPaymentCode: () {},
          onCancel: () {},
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Wallet code unavailable'), findsOneWidget);
    expect(find.byType(OfpayQrView), findsNothing);
  });

  testWidgets('explicit demo mode may still render the unsigned demo card', (
    WidgetTester tester,
  ) async {
    final state = WalletState(demoMode: true);
    state.forceSignedInForTest('user_sim', 'w_sim', 'dev_sim');

    await tester.pumpWidget(
      MaterialApp(
        home: ReceiveScreen(
          walletState: state,
          onScanPaymentCode: () {},
          onCancel: () {},
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Wallet code unavailable'), findsNothing);
    expect(find.byType(OfpayQrView), findsOneWidget);
  });
}
