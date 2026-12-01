// This is a basic Flutter widget test.
//
// To perform an interaction with a widget in your test, use the WidgetTester
// utility in the flutter_test package. For example, you can send tap and scroll
// gestures. You can also use WidgetTester to find child widgets in the widget
// tree, read text, and verify that the values of widget properties are correct.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:ofpay_app/check_payment_screen.dart';

void main() {
  Future<bool?> openPaymentScreenAndTap(
    WidgetTester tester,
    String buttonLabel,
  ) async {
    bool? decision;

    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) => Scaffold(
            body: Center(
              child: ElevatedButton(
                onPressed: () async {
                  decision = await Navigator.push<bool>(
                    context,
                    MaterialPageRoute(
                      builder: (_) => const CheckPaymentScreen(),
                    ),
                  );
                },
                child: const Text('Open payment'),
              ),
            ),
          ),
        ),
      ),
    );

    await tester.tap(find.text('Open payment'));
    await tester.pumpAndSettle();
    await tester.tap(find.text(buttonLabel));
    await tester.pumpAndSettle();

    return decision;
  }

  testWidgets('Accept returns an accepted result', (tester) async {
    expect(await openPaymentScreenAndTap(tester, 'Accept GH₵ 25.00'), isTrue);
  });

  testWidgets('Decline returns a declined result', (tester) async {
    expect(await openPaymentScreenAndTap(tester, 'Decline'), isFalse);
  });

  testWidgets('payment details remain usable on a short screen',
      (tester) async {
    tester.view.physicalSize = const Size(360, 480);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    await tester.pumpWidget(
      const MaterialApp(home: CheckPaymentScreen()),
    );
    await tester.pumpAndSettle();

    expect(find.text('Accept GH₵ 25.00'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
