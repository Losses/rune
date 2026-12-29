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
  final List<int> startedIds = [];
  int cancels = 0;
  Rect? cancelRect;
  Future<Rect?> Function()? onCancelDrag;
  final StreamController<AssistantDragEnd> _dragEnded =
      StreamController<AssistantDragEnd>.broadcast();

  /// The runner reports a drag end; by default for the last started drag.
  void endDrag(Rect rect, {int? id, bool withoutId = false}) =>
      _dragEnded.add(
        AssistantDragEnd(
          rect,
          dragId: withoutId ? null : id ?? startedIds.last,
        ),
      );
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
  Future<bool> startDrag(int dragId) {
    startDrags++;
    startedIds.add(dragId);
    return onStartDrag();
  }

  @override
  Future<Rect?> cancelDrag() {
    cancels++;
    return onCancelDrag?.call() ?? Future.value(cancelRect);
  }

  @override
  Stream<AssistantDragEnd> get dragEnded => _dragEnded.stream;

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
  late Completer<void> startTimeout;
  late List<Completer<void>> presence;
  late List<Widget> mounted;
  late AssistantWindowProcess process;

  setUp(() {
    platform = _FakePlatform();
    lines = [];
    exits = [];
    delays = [];
    watchdog = Completer<void>();
    startTimeout = Completer<void>();
    presence = [];
    mounted = [];
    process = AssistantWindowProcess(
      platform: platform,
      sendLine: lines.add,
      exitProcess: exits.add,
      delay: (duration) {
        delays.add(duration);
        if (duration == kAssistantDragWatchdog) return watchdog.future;
        if (duration == kAssistantDragStartTimeout) return startTimeout.future;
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

  AssistantInitMessage init({
    String characterName = 'Bellamy',
    Offset? place,
  }) => AssistantInitMessage(
    characterName: characterName,
    skin: 'Classic',
    announceEnabled: false,
    locale: AssistantIpcLocale.fromLocale(const Locale('en')),
    theme: const AssistantIpcTheme(
      brightness: Brightness.light,
      accentColor: 0xFF3366CC,
    ),
    playback: const AssistantPlaybackSnapshot(),
    place: place,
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

  testWidgets('init with a place opens there, inside the work area', (
    tester,
  ) async {
    for (final (place, at) in [
      (const Offset(300, 200), const Rect.fromLTWH(300, 200, 340, 360)),
      (const Offset(1700, 900), const Rect.fromLTWH(1580, 680, 340, 360)),
    ]) {
      platform = _FakePlatform();
      process = AssistantWindowProcess(
        platform: platform,
        sendLine: lines.add,
        exitProcess: exits.add,
        delay: (_) => Future.value(),
        runWidget: mounted.add,
      );
      feed(init(place: place));
      await tester.pump();
      expect(platform.rects.single, at);
    }
    // Its travels start from there.
    app().onDrag(const Offset(-80, -30));
    expect(platform.rects.last, const Rect.fromLTWH(1500, 650, 340, 360));
  });

  testWidgets('a place carries over at every display scale', (tester) async {
    platform.displays = [0, 0, 1280, 720, 0, 0, 1280, 693, 1.5, 1];
    await boot(tester);
    app().onDrag(const Offset(-200, -100));
    final left = platform.rects.last;
    feed(const AssistantShutdownMessage());
    await tester.pump();
    final place = sent().whereType<AssistantPlaceMessage>().single.place;

    platform = _FakePlatform()
      ..displays = [0, 0, 1280, 720, 0, 0, 1280, 693, 1.5, 1];
    process = AssistantWindowProcess(
      platform: platform,
      sendLine: lines.add,
      exitProcess: exits.add,
      delay: (_) => Future.value(),
      runWidget: mounted.add,
    );
    feed(init(place: place));
    await tester.pump();
    expect(platform.rects.single, left);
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

  Future<void> release(WidgetTester tester, Completer<void> completer) async {
    await tester.runAsync(() async {
      completer.complete();
      await Future<void>.delayed(Duration.zero);
    });
    await tester.pump();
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

  testWidgets('P1 a legacy drag stays on its own monitor in the logical space', (
    tester,
  ) async {
    platform
      ..desktopSpace = AssistantDesktopSpace.logical
      ..displays = mixedLogical.toList();
    await boot(tester);
    expect(platform.rects.last, const Rect.fromLTWH(1148, 598, 340, 360));
    // The Linux layer-shell runner cannot carry the window to another output,
    // so the move clamps to the monitor the character started on.
    app().onDrag(const Offset(1600, 0));
    expect(platform.rects.last, const Rect.fromLTWH(1172, 598, 340, 360));
    await frame(tester, 100, 0);
    expect(platform.rects.last.left, lessThanOrEqualTo(1172));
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

    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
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

    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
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

    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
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
    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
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

  testWidgets('N1 the watchdog cancels the runner drag and adopts its rect', (
    tester,
  ) async {
    await bootNative(tester);
    platform.cancelRect = const Rect.fromLTWH(2000, 300, 340, 360);
    await startNativeDrag(tester);
    app().onDragEnd();
    await tester.pump();
    await release(tester, watchdog);
    expect(platform.cancels, 1);
    final before = platform.rects.length;
    await frame(tester, 10, 0);
    expect(platform.rects, hasLength(before + 1));
    expect(platform.rects.last, const Rect.fromLTWH(2010, 300, 340, 360));
  });

  testWidgets('N1b an old runner without cancel_drag still frees the window', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onCancelDrag = () async => throw MissingPluginException();
    await startNativeDrag(tester);
    app().onDragEnd();
    await tester.pump();
    await release(tester, watchdog);
    final before = platform.rects.length;
    await frame(tester, 50, 0);
    expect(platform.rects, hasLength(before + 1));
  });

  testWidgets('N2 a drag_ended of an older drag is ignored', (tester) async {
    await bootNative(tester);
    await startNativeDrag(tester);
    final id = platform.startedIds.last;
    platform.endDrag(const Rect.fromLTWH(5, 5, 340, 360), id: id + 7);
    await tester.pump();
    final before = platform.rects.length;
    await frame(tester, 50, 0);
    expect(platform.rects, hasLength(before));

    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    await frame(tester, 60, 0);
    expect(platform.rects.last, const Rect.fromLTWH(2010, 300, 340, 360));
    expect(platform.startedIds.toSet(), hasLength(platform.startedIds.length));
  });

  testWidgets('N3 deltas during start_drag replay when it throws', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    final before = platform.rects.length;
    app().onDrag(const Offset(-40, 0));
    app().onDrag(const Offset(-10, 0));
    expect(platform.rects, hasLength(before));
    answer.completeError(MissingPluginException());
    await tester.pump();
    expect(platform.rects.last, const Rect.fromLTWH(1098, 598, 340, 360));
    app().onDrag(const Offset(-10, 0));
    expect(platform.rects.last, const Rect.fromLTWH(1088, 598, 340, 360));
  });

  testWidgets('N3b deltas during start_drag are dropped when it is refused', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    final before = platform.rects.length;
    app().onDrag(const Offset(-40, 0));
    answer.complete(false);
    await tester.pump();
    expect(platform.rects, hasLength(before));
    app().onDrag(const Offset(-10, 0));
    expect(platform.rects, hasLength(before));
  });

  testWidgets('N3c a start_drag that never answers times out into deltas', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onStartDrag = () => Completer<bool>().future;
    await startNativeDrag(tester);
    app().onDrag(const Offset(-40, 0));
    await release(tester, startTimeout);
    expect(platform.rects.last, const Rect.fromLTWH(1108, 598, 340, 360));
    expect(platform.cancels, 1);
  });

  testWidgets('N3d a late start_drag move is adopted after the timeout', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onStartDrag = () => Completer<bool>().future;
    platform.cancelRect = const Rect.fromLTWH(500, 300, 340, 360);
    await startNativeDrag(tester);
    await release(tester, startTimeout);
    await tester.pump();
    expect(platform.cancels, 1);
    await frame(tester, 0, 0);
    expect(platform.rects.last, const Rect.fromLTWH(500, 300, 340, 360));
    await frame(tester, 10, 0);
    expect(platform.rects.last, const Rect.fromLTWH(510, 300, 340, 360));
  });

  testWidgets('N3e a cancel rect is ignored once a new drag has started', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onStartDrag = () => Completer<bool>().future;
    final cancel = Completer<Rect?>();
    platform.onCancelDrag = () => cancel.future;
    await startNativeDrag(tester);
    await release(tester, startTimeout);
    // A new drag begins before the runner answers the cancel.
    app().onDragEnd();
    await startNativeDrag(tester);
    expect(platform.startDrags, 2);
    cancel.complete(const Rect.fromLTWH(500, 300, 340, 360));
    await tester.pump();
    await frame(tester, 0, 0);
    expect(platform.rects.last, isNot(const Rect.fromLTWH(500, 300, 340, 360)));
  });

  testWidgets('N3f a cancel rect is ignored after a replay clamped to the same origin', (
    tester,
  ) async {
    await bootNative(tester);
    platform.onStartDrag = () => Completer<bool>().future;
    // The first timed out drag leaves the window on the edge of the work area.
    await startNativeDrag(tester);
    app().onDrag(const Offset(10000, 10000));
    await release(tester, startTimeout);
    await tester.pump();
    app().onDragEnd();
    final edge = platform.rects.last;
    // The second replay clamps back to the same origin but still places.
    final cancel = Completer<Rect?>();
    platform.onCancelDrag = () => cancel.future;
    await startNativeDrag(tester);
    app().onDrag(const Offset(10000, 10000));
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    await tester.pump();
    expect(platform.cancels, 2);
    expect(platform.rects.last, edge);
    cancel.complete(const Rect.fromLTWH(500, 300, 340, 360));
    await tester.pump();
    await frame(tester, 0, 0);
    expect(platform.rects.last, isNot(const Rect.fromLTWH(500, 300, 340, 360)));
  });

  testWidgets('N4 a place that arrives during a refused start_drag applies', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    final before = platform.rects.length;
    await frame(tester, -50, 0);
    expect(platform.rects, hasLength(before));
    answer.complete(false);
    await tester.pump();
    expect(platform.rects, hasLength(before + 1));
    expect(platform.rects.last, const Rect.fromLTWH(1098, 598, 340, 360));
    await frame(tester, -50, 0);
    expect(platform.rects, hasLength(before + 1));
  });

  testWidgets('N4b a place that arrives during a granted start_drag waits', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    final before = platform.rects.length;
    await frame(tester, 50, 0);
    answer.complete(true);
    await tester.pump();
    expect(platform.rects, hasLength(before));
    platform.endDrag(const Rect.fromLTWH(2000, 300, 340, 360));
    await tester.pump();
    await frame(tester, 50, 0);
    expect(platform.rects, hasLength(before));
  });

  testWidgets('N5 a failed start_drag on an ended pan returns to idle', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    app().onDragEnd();
    answer.completeError(MissingPluginException());
    await tester.pump();
    platform.onStartDrag = () async => true;
    await startNativeDrag(tester);
    expect(platform.startDrags, 2);
  });

  testWidgets('N5b a reclamp deferred by start_drag runs when it is refused', (
    tester,
  ) async {
    await bootNative(tester);
    final answer = Completer<bool>();
    platform.onStartDrag = () => answer.future;
    await startNativeDrag(tester);
    platform.displays = mixedLogical.sublist(0, 10);
    platform._events.add('displays_changed');
    await tester.pump();
    final before = platform.rects.length;
    answer.complete(false);
    await tester.pump();
    expect(platform.rects, hasLength(before + 1));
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

  Rect characterBox() =>
      assistantWindowLayout(characterSize: kAssistantWindowSize).characterBox;

  testWidgets('P12 entering gives the whole character box input, then tightens', (
    tester,
  ) async {
    await boot(tester);
    feed(placeFrame(0, 0));
    await tester.pump();
    expect(platform.inputs.last, [characterBox()]);

    // No silhouette has been rasterized yet: an empty mask would make the
    // sheep click-through, so the whole box keeps the input.
    await release(tester, presence.last);
    expect(platform.inputs.last, [characterBox()]);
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
