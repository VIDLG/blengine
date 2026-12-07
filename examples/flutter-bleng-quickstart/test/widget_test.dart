import 'package:flutter/widgets.dart';
import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_bleng_quickstart/main.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('renders idle controls and surfaces startup failure cleanly',
      (WidgetTester tester) async {
    await tester.pumpWidget(
      BlengQuickstartApp(
        createCentral: () async {
          throw const BlengOperationException(
            BlengFailureInfo(
              domain: FailureDomain.lifecycle,
              code: 'central.platform_failure',
              message: 'Bluetooth unavailable in test',
            ),
          );
        },
      ),
    );

    expect(find.text('Status: idle'), findsOneWidget);
    await tester.tap(find.byKey(const Key('quickstart-start')));
    await tester.pumpAndSettle();

    expect(find.text('Status: failed'), findsOneWidget);
    expect(find.textContaining('Bluetooth unavailable in test'), findsOneWidget);
  });
}
