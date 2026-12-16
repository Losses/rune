import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/services.dart' show MissingPluginException;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart' show PlaybackMode, PlaybackState;
import 'package:rune/widgets/assistant/assistant_app.dart';
import 'package:rune/widgets/assistant/assistant_bounds.dart';
import 'package:rune/widgets/assistant/assistant_display.dart';
import 'package:rune/widgets/assistant/assistant_ipc.dart';
import 'package:rune/widgets/assistant/assistant_process.dart';
import 'package:rune/widgets/assistant/assistant_renderer.dart';
import 'package:rune/widgets/assistant/assistant_window_channel.dart';

class _FakePlatform implements AssistantWindowPlatform {
  @override
  AssistantDesktopSpace desktopSpace = AssistantDesktopSpace.physical;
  @override
  bool nativeDrag = false;
  Future<bool> Function() onStartDrag = () async => true;
  int startDrags = 0;
  final StreamController<Rect> _dragEnded = StreamController<Rect>.broadcast();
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
  Future<bool> startDrag() {
    startDrags++;
    return onStartDrag();
  }

  @override
  Stream<Rect> get dragEnded => _dragEnded.stream;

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
  late Completer<void> watchdog;
  late List<Completer<void>> presence;
  late List<Widget> mounted;
  late AssistantWindowProcess process;

  setUp(() {
    platform = _FakePlatform();
    lines = [];
    exits = [];
    delays = [];
    watchdog = Completer<void>();
    presence = [];
    mounted = [];
    process = AssistantWindowProcess(
      platform: platform,
      sendLine: lines.add,
      exitProcess: exits.add,
      delay: (duration) {
        delays.add(duration);
        if (duration == kAssistantDragWatchdog) return watchdog.future;
        if (duration == kAssistantPresenceDuration) {
          final completer = Completer<void>();
          presence.add(completer);
          return completer.future;
        }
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

  AssistantFrameMessage placeFrame(double left, double top) =>
      AssistantFrameMessage(
        visible: true,
        facing: -1,
        left: left,
        top: top,
        blocks: Float32List(0),
        jumps: Float32List(0),
      );

  Future<void> frame(WidgetTester tester, double left, double top) async {
    feed(placeFrame(left, top));
    await tester.pump();
  }

  // Mixed DPI as macOS reports it: a 2x primary and a 1x screen to its right.
  const mixedLogical = <double>[
    0, 0, 1512, 982, 0, 33, 1512, 949, 2, 1, //
    1512, 0, 1920, 1080, 1512, 25, 1920, 1055, 1, 0,
  ];

  Future<void> bootNative(WidgetTester tester) async {
    platform
      ..desktopSpace = AssistantDesktopSpace.logical
      ..nativeDrag = true
      ..displays = mixedLogical.toList();
    await boot(tester);
  }

  Future<void> startNativeDrag(WidgetTester tester) async {
    app().onDragStart();
    await tester.pump();
  }

  testWidgets('P8 windows: mixed-DPI physical space keeps its numbers', (
    tester,
  ) async {
    platform.displays = [
      0, 0, 1920, 1080, 0, 0, 1920, 1040, 1, 1, //
      1280, 0, 1920, 1080, 1280, 0, 1920, 1050, 1.5, 0,
    ];
    await boot(tester);
    expect(platform.rects.last, const Rect.fromLTWH(1556, 656, 340, 360));
    app().onDrag(const Offset(100, 0));
    expect(platform.rects.last, const Rect.fromLTWH(1580, 656, 340, 360));
    app().onDrag(const Offset(-100, -50));
    expect(platform.rects.last, const Rect.fromLTWH(1480, 606, 340, 360));
    await frame(tester, -200, -40);
    expect(platform.rects.last, const Rect.fromLTWH(1280, 566, 340, 360));
    await frame(tester, 30, 10);
    expect(platform.rects.last, const Rect.fromLTWH(1510, 616, 340, 360));
  });

  testWidgets('P9 linux: one scale gives the old numbers in the logical space', (
    tester,
  ) async {
    platform
      ..desktopSpace = AssistantDesktopSpace.logical
      ..displays = [0, 0, 1440, 900, 0, 32, 1440, 868, 2, 1];
    await boot(tester);
    expect(platform.rects.last, const Rect.fromLTWH(1076, 516, 340, 360));
    app().onDrag(const Offset(-100, -50));
    expect(platform.rects.last, const Rect.fromLTWH(976, 466, 340, 360));
    await frame(tester, -60, -20);
    expect(platform.rects.last, const Rect.fromLTWH(916, 446, 340, 360));
  });

  testWidgets('P1 a legacy drag crosses to a 1x monitor in the logical space', (
    tester,
  ) async {
    platform
      ..desktopSpace = AssistantDesktopSpace.logical
      ..displays = mixedLogical.toList();
    await boot(tester);
    expect(platform.rects.last, const Rect.fromLTWH(1148, 598, 340, 360));
    app().onDrag(const Offset(1600, 0));
    expect(platform.rects.last, const Rect.fromLTWH(2748, 598, 340, 360));

    // P2: a command travel stays on the second monitor.
    await frame(tester, 100, 0);
    expect(platform.rects.last, const Rect.fromLTWH(2848, 598, 340, 360));
  });

  testWidgets('P3 a native drag sends no set_rect and re-anchors on drag_ended', (
    tester,
  ) async {
    await bootNative(tester);
    final before = platform.rects.length;
    await startNativeDrag(tester);
    expect(platform.startDrags, 1);
    app().onDrag(const Offset(30, 30));
    expect(platform.rects, hasLength(before));

    platform._dragEnded.add(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    expect(platform.rects, hasLength(before));
    await frame(tester, 10, 0);
    expect(platform.rects.last, const Rect.fromLTWH(2010, 300, 340, 360));
  });

  testWidgets('P4 command frames during a native drag do not move the window', (
    tester,
  ) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    final before = platform.rects.length;
    await frame(tester, 50, 0);
    await frame(tester, 60, 0);
    expect(platform.rects, hasLength(before));

    platform._dragEnded.add(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    await frame(tester, 70, 0);
    expect(platform.rects.last, const Rect.fromLTWH(2010, 300, 340, 360));
  });

  testWidgets('P5 a display change during a native drag reclamps after it', (
    tester,
  ) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    final before = platform.rects.length;
    // The second monitor is unplugged mid-drag.
    platform.displays = mixedLogical.sublist(0, 10);
    platform._events.add('displays_changed');
    await tester.pump();
    expect(platform.rects, hasLength(before));

    platform._dragEnded.add(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    expect(platform.rects, hasLength(before + 1));
    expect(platform.rects.last, const Rect.fromLTWH(1172, 300, 340, 360));
  });

  testWidgets('P6 a refused or failing startDrag leaves deltas as they should be', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onStartDrag = () async => false;
    final before = platform.rects.length;
    await startNativeDrag(tester);
    app().onDrag(const Offset(-40, 0));
    expect(platform.rects, hasLength(before));
  });

  testWidgets('P6 a startDrag that throws falls back to deltas', (tester) async {
    await bootNative(tester);
    platform.onStartDrag = () async => throw MissingPluginException();
    await startNativeDrag(tester);
    app().onDrag(const Offset(-40, 0));
    expect(platform.rects.last, const Rect.fromLTWH(1108, 598, 340, 360));
  });

  testWidgets('P7a a long native drag never trips the watchdog', (tester) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    final before = platform.rects.length;
    // The pan is still running (no onDragEnd): the watchdog must not even start.
    expect(delays, isNot(contains(kAssistantDragWatchdog)));
    watchdog.complete();
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    await frame(tester, 40, 0);
    await frame(tester, 50, 0);
    expect(platform.rects, hasLength(before));
  });

  testWidgets('P7b the watchdog runs after the pan ends and frees the window', (
    tester,
  ) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    app().onDragEnd();
    await tester.pump();
    expect(delays, contains(kAssistantDragWatchdog));
    await frame(tester, 40, 0);
    final before = platform.rects.length;
    expect(platform.rects, hasLength(before));

    await tester.runAsync(() async {
      watchdog.complete();
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
    await frame(tester, 50, 0);
    expect(platform.rects, hasLength(before + 1));
  });

  testWidgets('P7c drag_ended after the pan ends cancels the watchdog', (
    tester,
  ) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    app().onDragEnd();
    await tester.pump();
    platform._dragEnded.add(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    final before = platform.rects.length;
    await tester.runAsync(() async {
      watchdog.complete();
      await Future<void>.delayed(Duration.zero);
    });
    await frame(tester, 10, 0);
    expect(platform.rects, hasLength(before + 1));
    expect(platform.rects.last, const Rect.fromLTWH(2010, 300, 340, 360));
  });

  testWidgets('P10 the input region is still synced on a native-drag runner', (
    tester,
  ) async {
    await bootNative(tester);
    expect(platform.inputs, isNotEmpty);
    feed(const AssistantBubbleDialogueMessage(text: 'Now playing: Song'));
    await tester.pump();
    expect(platform.inputs.last, hasLength(1));
  });

  testWidgets('P11 a drag re-bases the rest so the next travel does not jump', (
    tester,
  ) async {
    await boot(tester);
    await frame(tester, -100, 0);
    expect(platform.rects.last, const Rect.fromLTWH(1456, 656, 340, 360));
    app().onDrag(const Offset(-50, 0));
    expect(platform.rects.last, const Rect.fromLTWH(1406, 656, 340, 360));
    await frame(tester, -90, 0);
    expect(platform.rects.last, const Rect.fromLTWH(1416, 656, 340, 360));
  });

  Future<void> release(WidgetTester tester, Completer<void> completer) async {
    await tester.runAsync(() async {
      completer.complete();
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
  }

  Rect characterBox() =>
      assistantWindowLayout(characterSize: kAssistantWindowSize).characterBox;

  testWidgets('P12 entering gives the whole character box input, then tightens', (
    tester,
  ) async {
    await boot(tester);
    feed(placeFrame(0, 0));
    await tester.pump();
    expect(platform.inputs.last, [characterBox()]);

    await release(tester, presence.last);
    expect(platform.inputs.last, isEmpty);
  });

  testWidgets('P13 hiding keeps input through the fade, a new show cancels it', (
    tester,
  ) async {
    await boot(tester);
    feed(placeFrame(0, 0));
    await tester.pump();
    final entered = presence.last;
    feed(
      AssistantFrameMessage(
        visible: false,
        facing: -1,
        left: 0,
        top: 0,
        blocks: Float32List(0),
        jumps: Float32List(0),
      ),
    );
    await tester.pump();
    // Still the fade: input stays; the superseded entry timer changes nothing.
    expect(platform.inputs.last, [characterBox()]);
    await release(tester, entered);
    expect(platform.inputs.last, [characterBox()]);

    // Shown again before the clearing timer fires: the clearing is cancelled.
    final hiding = presence[1];
    feed(placeFrame(0, 0));
    await tester.pump();
    await release(tester, hiding);
    expect(platform.inputs.last, [characterBox()]);
  });

  testWidgets('P13b a hide that is left alone clears the input after the fade', (
    tester,
  ) async {
    await boot(tester);
    feed(placeFrame(0, 0));
    await tester.pump();
    feed(
      AssistantFrameMessage(
        visible: false,
        facing: -1,
        left: 0,
        top: 0,
        blocks: Float32List(0),
        jumps: Float32List(0),
      ),
    );
    await tester.pump();
    expect(platform.inputs.last, [characterBox()]);
    await release(tester, presence.last);
    expect(platform.inputs.last, isEmpty);
  });

  testWidgets('P14 a turn swaps in the whole box at once, without waiting', (
    tester,
  ) async {
    await boot(tester);
    AssistantFrameMessage facing(int dir) => AssistantFrameMessage(
      visible: true,
      facing: dir,
      left: 0,
      top: 0,
      blocks: Float32List.fromList([1, 2, 3, 4]),
      jumps: Float32List(0),
    );
    feed(facing(-1));
    await tester.pump();
    await release(tester, presence.last);

    feed(facing(1));
    // No pump, no 250 ms wait: the swap happens inside the frame handler.
    expect(platform.inputs.last, [characterBox()]);
  });
}
