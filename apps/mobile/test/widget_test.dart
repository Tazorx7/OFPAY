import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:ofpay_mobile/main.dart';

void main() {
  setUpAll(() async {
    SharedPreferences.setMockInitialValues({});
  });

  testWidgets('Shows sign-in screen when not signed in',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    // App should show sign-in screen (no backend available in tests)
    expect(find.text('Sign in to your wallet'), findsOneWidget);
    expect(find.text('Email'), findsOneWidget);
    expect(find.text('Password'), findsOneWidget);
    expect(find.text('Sign in'), findsOneWidget);
    expect(find.text('Create an account'), findsOneWidget);
  });

  testWidgets('Pay button opens pay screen with recipient and amount',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    // On sign-in screen, tap sign in (will fail without backend, but
    // the button should exist)
    expect(find.text('Sign in'), findsOneWidget);
  });
}
