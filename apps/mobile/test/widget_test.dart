import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:ofpay_mobile/main.dart';

void main() {
  setUpAll(() async {
    SharedPreferences.setMockInitialValues({});
    FlutterSecureStorage.setMockInitialValues({});
  });

  testWidgets('Shows sign-in screen when not signed in',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    expect(find.text('Sign in to your wallet'), findsOneWidget);
    expect(find.text('Phone number'), findsOneWidget);
    expect(find.text('Password'), findsOneWidget);
    expect(find.text('Sign in'), findsOneWidget);
    expect(find.text('Create an account'), findsOneWidget);
  });

  testWidgets('Create an account opens the registration form',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    await tester.tap(find.text('Create an account'));
    await tester.pumpAndSettle();

    expect(find.text('Create your wallet'), findsOneWidget);
    expect(find.text('Display name (optional)'), findsOneWidget);
    expect(find.text('Create account'), findsOneWidget);
    expect(find.text('Back to sign in'), findsOneWidget);
  });
}
