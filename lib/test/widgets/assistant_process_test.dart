import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart' show PlaybackMode, PlaybackState;
import 'package:rune/widgets/assistant/assistant_app.dart';
import 'package:rune/widgets/assistant/assistant_ipc.dart';
import 'package:rune/widgets/assistant/assistant_process.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';
import 'package:rune/widgets/assistant/assistant_window_channel.dart';

class _FakePlatform implements AssistantWindowPlatform {
  List<double> displays = [0, 0, 1920, 1080, 0, 0, 1920, 1040, 1, 1];
  final List<Rect> rects = [];
  final List<List<Rect>> inputs = [];
  final StreamController<String> _events = StreamController<String>.broadcast();
  int shown = 0;
  int detached = 0;

  @override
  Future<List<double>> displayInfo() async => displays;

  @override
  Future<void> setRect(Rect rect) async => rects.add(rect);

  @override
  Future<void> setInput(List<Rect> rects) async => inputs.add(rects);

  @override
  Future<void> showWindow() async => shown++;

  @override
  Future<void> detach() async => detached++;

  @override
  Stream<String> get events => _events.stream;
}

void main() {
  late _FakePlatform platform;
  late List<String> lines;
  late List<int> exits;
  late List<Duration> delays;
  late List<Widget> mounted;
  late AssistantWindowProcess process;

  setUp(() {
    platform = _FakePlatform();
    lines = [];
    exits = [];
    delays = [];
    mounted = [];
    process = AssistantWindowProcess(
      platform: platform,
      sendLine: lines.add,
      exitProcess: exits.add,
      delay: (duration) {
        delays.add(duration);
        return Future.value();
      },
      runWidget: mounted.add,
    );
  });

  List<AssistantChildMessage> sent() => [
    for (final line in lines)
      if (decodeAssistantIpcLine(line, requirePrefix: true) case final json?)
        if (AssistantChildMessage.fromJson(json) case final message?) message,
  ];

  AssistantApp app() => mounted.last as AssistantApp;

  void feed(AssistantHostMessage message) =>
      process.handleLine(encodeAssistantIpcLine(message.toJson()));

  AssistantInitMessage init() => AssistantInitMessage(
    characterName: 'Bellamy',
    skin: 'Classic',
    announceEnabled: false,
    locale: AssistantIpcLocale.fromLocale(const Locale('en')),
    theme: const AssistantIpcTheme(
      brightness: Brightness.light,
      accentColor: 0xFF3366CC,
    ),
    playback: const AssistantPlaybackSnapshot(),
  );

  Future<void> boot(WidgetTester tester) async {
    feed(init());
    await tester.pump();
  }

  testWidgets('init boots the window at the bottom right and reports ready', (
    tester,
  ) async {
    await boot(tester);

    expect(sent().last, isA<AssistantReadyMessage>());
    expect(platform.shown, 1);
    expect(platform.rects.single, const Rect.fromLTWH(1556, 656, 340, 360));
    // Nothing is interactive until a pose arrives: fully click-through.
    expect(platform.inputs.last, isEmpty);
    expect(app().locale, const Locale('en'));
    expect(app().brightness, Brightness.light);
    expect(app().character.name, 'Bellamy');
  });

  testWidgets('noise and unknown lines are dropped', (tester) async {
    await boot(tester);
    final before = lines.length;
    process.handleLine('not json');
    process.handleLine('{"type":"bogus"}');
    process.handleLine('{"type":"init"}');
    await tester.pump();
    expect(lines.length, before);
    expect(exits, isEmpty);
  });

  testWidgets('a dialogue line opens the bubble input and an empty one hides it', (
    tester,
  ) async {
    await boot(tester);
    feed(const AssistantBubbleDialogueMessage(text: 'Now playing: Song'));
    await tester.pump();
    expect(platform.inputs.last, hasLength(1));

    feed(const AssistantBubbleDialogueMessage(text: ''));
    await tester.pump();
    expect(platform.inputs.last, isEmpty);
  });

  testWidgets('settings update the skin and the announce flag', (tester) async {
    await boot(tester);
    feed(const AssistantSettingsMessage(skin: 'Punk', announceEnabled: true));
    await tester.pump();
    expect(app().skin.value.name, 'Punk');
    expect(app().announceEnabled(), isTrue);
  });

  testWidgets('a theme change remounts with the new brightness and locale', (
    tester,
  ) async {
    await boot(tester);
    feed(
      AssistantThemeMessage(
        theme: const AssistantIpcTheme(brightness: Brightness.dark),
        locale: AssistantIpcLocale.fromLocale(const Locale('ja')),
      ),
    );
    await tester.pump();
    expect(app().brightness, Brightness.dark);
    expect(app().locale, const Locale('ja'));
  });

  testWidgets('playback snapshots mirror and controls write back over IPC', (
    tester,
  ) async {
    await boot(tester);
    feed(
      const AssistantPlaybackMessage(
        playback: AssistantPlaybackSnapshot(
          title: 'Song',
          state: PlaybackState.playing,
          trackKey: 'local#a',
          isLiked: true,
        ),
      ),
    );
    await tester.pump();
    expect(app().playback.snapshot.title, 'Song');

    app().playback.onPlayPause!();
    app().playback.onPrevious!();
    app().playback.onNext!();
    app().playback.onMode!(PlaybackMode.shuffle);
    app().playback.toggleLiked();
    expect(
      sent().whereType<AssistantPlaybackActionMessage>().map((m) => m.action),
      [
        AssistantPlaybackAction.playPause,
        AssistantPlaybackAction.previous,
        AssistantPlaybackAction.next,
        AssistantPlaybackAction.mode,
      ],
    );
    expect(
      sent().whereType<AssistantPlaybackActionMessage>().last.mode,
      PlaybackMode.shuffle,
    );
    expect(sent().whereType<AssistantToggleLikedMessage>().single.liked, isFalse);
  });

  testWidgets('the options bubble writes announce and skin back over IPC', (
    tester,
  ) async {
    await boot(tester);
    app().onAnnounceChanged(true);
    app().onSkinChanged('Punk');
    expect(sent().whereType<AssistantSetAnnounceMessage>().single.enabled, isTrue);
    expect(sent().whereType<AssistantSetSkinMessage>().single.skin, 'Punk');
    expect(app().skin.value.name, 'Punk');
  });

  testWidgets('a drag moves the window and clamps to the work area', (
    tester,
  ) async {
    await boot(tester);
    app().onDrag(const Offset(-100, -50));
    expect(platform.rects.last, const Rect.fromLTWH(1456, 606, 340, 360));

    app().onDrag(const Offset(10000, 10000));
    expect(platform.rects.last, const Rect.fromLTWH(1580, 680, 340, 360));
  });

  testWidgets('a command travel moves the window, clamped to the work area', (
    tester,
  ) async {
    await boot(tester);
    feed(
      AssistantFrameMessage(
        visible: true,
        facing: -1,
        left: 100000,
        top: 0,
        blocks: Float32List(0),
        jumps: Float32List(0),
      ),
    );
    await tester.pump();
    expect(platform.rects.last.right, 1920);
    expect(platform.rects.last.top, greaterThanOrEqualTo(0));
  });

  testWidgets('shutdown plays the exit envelope, detaches and exits zero', (
    tester,
  ) async {
    await boot(tester);
    feed(const AssistantShutdownMessage());
    await tester.pump();

    expect(
      delays.single,
      kAssistantPresenceDuration + const Duration(milliseconds: 40),
    );
    expect(platform.detached, 1);
    expect(exits, [0]);

    // Lines after shutdown are ignored.
    feed(const AssistantBubbleDialogueMessage(text: 'late'));
    await tester.pump();
    expect(platform.inputs.last, isEmpty);
  });

  testWidgets('EOF exits at once without the exit animation', (tester) async {
    await boot(tester);
    process.handleEof();
    expect(exits, [0]);
    expect(delays, isEmpty);
    expect(platform.detached, 0);
  });

  testWidgets('a close request reports closed and shuts down', (tester) async {
    await boot(tester);
    platform._events.add('window_close_requested');
    await tester.pump();
    expect(sent().whereType<AssistantClosedMessage>(), hasLength(1));
    expect(exits, [0]);
    expect(platform.detached, 1);
  });

  testWidgets('a blur hides the open bubble', (tester) async {
    await boot(tester);
    feed(const AssistantBubbleDialogueMessage(text: 'Now playing: Song'));
    await tester.pump();
    expect(platform.inputs.last, isNotEmpty);

    platform._events.add('window_blurred');
    await tester.pump();
    expect(platform.inputs.last, isEmpty);
  });
}