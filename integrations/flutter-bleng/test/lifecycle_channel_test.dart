import 'package:flutter/services.dart';
import 'package:flutter_bleng/flutter_bleng.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel(MethodChannelBlengLifecycleBridge.channelName);
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  tearDown(() {
    messenger.setMockMethodCallHandler(channel, null);
  });

  test('forwards ensureReady, hold, and retire over lifecycle MethodChannel', () async {
    final recorded = <List<Object?>>[];
    messenger.setMockMethodCallHandler(channel, (MethodCall call) async {
      recorded.add(<Object?>[call.method, call.arguments]);
      switch (call.method) {
        case 'ensureReady':
          return true;
        case 'hold':
          return true;
        case 'retire':
          return null;
      }
      return null;
    });

    const bridge = MethodChannelBlengLifecycleBridge();
    await bridge.ensureReady();
    await bridge.hold(12345);
    await bridge.retire(12345);
    await bridge.retire(null);

    expect(recorded, <List<Object?>>[
      <Object?>['ensureReady', null],
      <Object?>['hold', <Object?, Object?>{'ownerId': '12345'}],
      <Object?>['retire', <Object?, Object?>{'ownerId': '12345'}],
      <Object?>['retire', <Object?, Object?>{'ownerId': ''}],
    ]);
  });

  test('throws BlengOperationException when hold is refused', () async {
    messenger.setMockMethodCallHandler(channel, (MethodCall call) async {
      if (call.method == 'hold') {
        return false;
      }
      return true;
    });

    const bridge = MethodChannelBlengLifecycleBridge();
    await expectLater(
      bridge.hold(9),
      throwsA(
        isA<BlengOperationException>().having(
          (e) => e.failure.code,
          'code',
          'lifecycle.hold_failed',
        ),
      ),
    );
  });
}
