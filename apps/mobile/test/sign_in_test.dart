import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/screens/sign_in_screen.dart';
import 'package:ofpay_mobile/state/wallet_state.dart';

void main() {
  testWidgets('uses phone number fields and can register a real account', (
    WidgetTester tester,
  ) async {
    final state = WalletState(demoMode: true);
    var signedIn = false;

    await tester.pumpWidget(
      MaterialApp(
        home: SignInScreen(
          walletState: state,
          onSignedIn: () => signedIn = true,
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Phone number'), findsOneWidget);
    expect(find.text('Email'), findsNothing);

    await tester.tap(find.text('Create an account'));
    await tester.pumpAndSettle();

    expect(find.text('Create your wallet'), findsOneWidget);
    expect(find.text('Display name (optional)'), findsOneWidget);

    await tester.enterText(find.byType(TextField).at(0), 'Ama Mensah');
    await tester.enterText(find.byType(TextField).at(1), '+233201234567');
    await tester.enterText(find.byType(TextField).at(2), 'long enough');

    await tester.tap(find.text('Create account'));
    await tester.pumpAndSettle();

    expect(signedIn, isTrue);
    expect(state.isSignedIn, isTrue);
  });

  testWidgets('sign in submits phone number and password', (
    WidgetTester tester,
  ) async {
    final state = WalletState(demoMode: true);
    var signedIn = false;

    await tester.pumpWidget(
      MaterialApp(
        home: SignInScreen(
          walletState: state,
          onSignedIn: () => signedIn = true,
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.enterText(find.byType(TextField).at(0), '+233200000001');
    await tester.enterText(find.byType(TextField).at(1), 'ofpay-demo-a');

    await tester.tap(find.text('Sign in'));
    await tester.pumpAndSettle();

    expect(signedIn, isTrue);
    expect(state.isSignedIn, isTrue);
  });
}
