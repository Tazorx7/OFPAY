import 'package:flutter_test/flutter_test.dart';
import 'package:ofpay_mobile/main.dart';

void main() {
  testWidgets('Renders OFPAY wallet home screen and navigates bottom bar',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    // Verify Wallet screen elements
    expect(find.text('OFPAY'), findsNothing); // Already signed in
    expect(find.text('Kwame Mensah'), findsOneWidget);
    expect(find.text('Wallet balance'), findsOneWidget);
    expect(find.text('GH₵ 1,280.50'), findsOneWidget);
    expect(find.text('Available to spend offline'), findsOneWidget);
    expect(find.text('GH₵ 320.00'), findsOneWidget);
    expect(find.text('Pay'), findsOneWidget);
    expect(find.text('Receive'), findsOneWidget);

    // Verify recent activity transactions and status badges
    expect(find.text('Recent activity'), findsOneWidget);
    expect(find.text('Ama Asante'), findsOneWidget);
    expect(find.text('-GH₵ 25.00'), findsOneWidget);
    expect(find.text('Pending'), findsOneWidget);

    // Navigate to Activity tab
    await tester.tap(find.text('Activity'));
    await tester.pumpAndSettle();

    expect(find.text('Pending is not final'), findsOneWidget);
    expect(find.text('A pending payment is final once it is confirmed.'),
        findsOneWidget);

    // Navigate to Security tab
    await tester.tap(find.text('Security'));
    await tester.pumpAndSettle();

    expect(find.text('Your keys stay on this phone'), findsOneWidget);
    expect(find.text('Report lost phone'), findsOneWidget);

    // Return to Wallet tab
    await tester.tap(find.text('Wallet'));
    await tester.pumpAndSettle();

    expect(find.text('Wallet balance'), findsOneWidget);
  });

  testWidgets('Pay button opens pay screen with recipient and amount',
      (WidgetTester tester) async {
    await tester.pumpWidget(const OfpayApp());
    await tester.pumpAndSettle();

    // Tap Pay button
    await tester.tap(find.text('Pay'));
    await tester.pumpAndSettle();

    expect(find.text('Scan the receiver\'s QR code'), findsNothing);
    expect(find.text('Recipient: Ama Asante'), findsOneWidget);
    expect(find.text('Continue'), findsOneWidget);

    // Tap Continue
    await tester.tap(find.text('Continue'));
    await tester.pumpAndSettle();

    // Verify Confirm payment screen
    expect(find.text('Confirm payment'), findsOneWidget);
    expect(find.text('Confirm with fingerprint'), findsOneWidget);
    expect(find.text('Signed on this phone'), findsOneWidget);
  });
}
