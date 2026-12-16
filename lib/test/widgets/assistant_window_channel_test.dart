import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/assistant/assistant_display.dart';
import 'package:rune/widgets/assistant/assistant_window_channel.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const name = 'ci.not.rune/assistant_window';
  const codec = StandardMethodCodec();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  Future<void> deliver(String method, Object? arguments) async {
    await messenger.handlePlatformMessage(
      name,
      codec.encodeMethodCall(MethodCall(method, arguments)),
      (_) {},
    );
  }

  AssistantWindowChannel channel() => AssistantWindowChannel(
    desktopSpace: AssistantDesktopSpace.logical,
    nativeDrag: true,
  );

  tearDown(() {
    messenger.setMockMethodCallHandler(const MethodChannel(name), null);
  });

  test('C1 drag_ended becomes a rect and is not a plain event', () async {
    final c = channel();
    final rects = <Rect>[];
    final events = <String>[];
    c.dragEnded.listen(rects.add);
    c.events.listen(events.add);
    await deliver('drag_ended', <Object?>[1.0, 2, 3, 4]);
    await deliver('window_blurred', null);
    await Future<void>.delayed(Duration.zero);
    expect(rects, [const Rect.fromLTWH(1, 2, 3, 4)]);
    expect(events, ['window_blurred']);
  });

  test('C2 a malformed drag_ended is dropped without throwing', () async {
    final c = channel();
    final rects = <Rect>[];
    c.dragEnded.listen(rects.add);
    await deliver('drag_ended', <Object?>[1, 2]);
    await deliver('drag_ended', 'nope');
    await Future<void>.delayed(Duration.zero);
    expect(rects, isEmpty);
  });

  test('C3 startDrag maps true, false and null', () async {
    final answers = <Object?>[true, false, null];
    messenger.setMockMethodCallHandler(
      const MethodChannel(name),
      (call) async => call.method == 'start_drag' ? answers.removeAt(0) : null,
    );
    final c = channel();
    expect(await c.startDrag(), isTrue);
    expect(await c.startDrag(), isFalse);
    expect(await c.startDrag(), isFalse);
  });

  test('C4 each platform gets its desktop space and drag mode', () {
    final mac = AssistantWindowChannel.forPlatform(TargetPlatform.macOS);
    expect(mac.desktopSpace, AssistantDesktopSpace.logical);
    expect(mac.nativeDrag, isTrue);
    final linux = AssistantWindowChannel.forPlatform(TargetPlatform.linux);
    expect(linux.desktopSpace, AssistantDesktopSpace.logical);
    expect(linux.nativeDrag, isFalse);
    final windows = AssistantWindowChannel.forPlatform(TargetPlatform.windows);
    expect(windows.desktopSpace, AssistantDesktopSpace.physical);
    expect(windows.nativeDrag, isFalse);
  });
}
