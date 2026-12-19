import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../../bindings/bindings.dart';
import '../../../l10n/app_localizations.dart';
import '../../../providers/status.dart';
import '../../../utils/format_time.dart';
import '../../../utils/platform.dart';
import '../../../widgets/directional_input/directional_input_scope.dart';
import '../../../widgets/directional_input/directional_slider.dart';
import '../../../widgets/playback_controller/seek_bar.dart';

Widget _app(Widget home, {bool Function(BuildContext)? onPlayPause}) =>
    FluentApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      builder: (context, child) =>
          DirectionalInputScope(onPlayPause: onPlayPause, child: child!),
      home: ScaffoldPage(content: home),
    );

/// Presses Back as a remote does. Of the keyboards the test harness has,
/// only the web's can send the key.
Future<void> _back(WidgetTester tester) => tester.sendKeyEvent(
  LogicalKeyboardKey.goBack,
  platform: 'web',
  physicalKey: PhysicalKeyboardKey.browserBack,
);

double _shown(WidgetTester tester) =>
    tester.widget<Slider>(find.byType(Slider)).value;

/// Whether the slider is drawn as being adjusted.
bool _filled(WidgetTester tester) {
  final box = tester.widget<DecoratedBox>(
    find
        .descendant(
          of: find.byType(DirectionalSlider),
          matching: find.byType(DecoratedBox),
        )
        .first,
  );
  return (box.decoration as BoxDecoration).color != null;
}

void main() {
  tearDown(() => debugIsTvOS = null);

  group('a slider with a remote', () {
    late FocusNode slider;
    late FocusNode above;
    late FocusNode below;
    late FocusNode before;
    late FocusNode after;
    late List<double> commits;
    late double value;

    /// What Play/Pause does, and null when the app takes no such key.
    bool Function(BuildContext)? playPause;

    setUp(() {
      slider = FocusNode(debugLabel: 'slider');
      above = FocusNode(debugLabel: 'above');
      below = FocusNode(debugLabel: 'below');
      before = FocusNode(debugLabel: 'before');
      after = FocusNode(debugLabel: 'after');
      for (final node in [slider, above, below, before, after]) {
        addTearDown(node.dispose);
      }
      commits = [];
      value = 50;
      playPause = null;
    });

    Widget button(FocusNode node, String label) =>
        Button(focusNode: node, onPressed: () {}, child: Text(label));

    Widget form({bool vertical = false, Object? resetKey}) => _app(
      StatefulBuilder(
        builder: (context, setState) => Column(
          children: [
            button(above, 'Above'),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                button(before, 'Before'),
                SizedBox(
                  width: vertical ? 40 : 300,
                  height: vertical ? 150 : 40,
                  child: DirectionalSlider(
                    focusNode: slider,
                    value: value,
                    step: 10,
                    vertical: vertical,
                    resetKey: resetKey,
                    onCommit: (next) => setState(() {
                      commits.add(next);
                      value = next;
                    }),
                    builder: (context, shown) => Slider(
                      vertical: vertical,
                      value: shown,
                      onChanged: (next) => commits.add(next),
                    ),
                  ),
                ),
                button(after, 'After'),
              ],
            ),
            button(below, 'Below'),
          ],
        ),
      ),
      onPlayPause: playPause,
    );

    Future<void> focusSlider(WidgetTester tester) async {
      slider.requestFocus();
      await tester.pump();
      expect(slider.hasPrimaryFocus, isTrue);
    }

    testWidgets('only moves the focus in every direction while browsing', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      for (final (key, target, back) in [
        (LogicalKeyboardKey.arrowDown, below, LogicalKeyboardKey.arrowUp),
        (LogicalKeyboardKey.arrowUp, above, LogicalKeyboardKey.arrowDown),
        (LogicalKeyboardKey.arrowLeft, before, LogicalKeyboardKey.arrowRight),
        (LogicalKeyboardKey.arrowRight, after, LogicalKeyboardKey.arrowLeft),
      ]) {
        await focusSlider(tester);
        await tester.sendKeyEvent(key);
        await tester.pump();
        expect(target.hasPrimaryFocus, isTrue, reason: '$key leaves');
        await tester.sendKeyEvent(back);
        await tester.pump();
        expect(slider.hasPrimaryFocus, isTrue, reason: '$back returns');
      }
      expect(_shown(tester), 50);
      expect(commits, isEmpty);
    });

    testWidgets('changes a shown value after Select and commits it once', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);
      expect(_filled(tester), isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(_filled(tester), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(slider.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 60);
      expect(commits, isEmpty);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(commits, [60]);
      expect(_filled(tester), isFalse);
      expect(slider.hasPrimaryFocus, isTrue);

      // Browsing again: the same key moves the focus.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(after.hasPrimaryFocus, isTrue);
      expect(commits, [60]);
    });

    testWidgets('commits the value it started from once that was moved away '
        'from, and nothing when it never was', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(commits, isEmpty);
      expect(_filled(tester), isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(_shown(tester), 50);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(commits, [50]);
    });

    testWidgets('keeps the value when a direction across it has nowhere to '
        'lead', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(
        _app(
          Center(
            child: SizedBox(
              width: 300,
              height: 40,
              child: DirectionalSlider(
                focusNode: slider,
                value: value,
                step: 10,
                onCommit: commits.add,
                builder: (context, shown) =>
                    Slider(value: shown, onChanged: (_) {}),
              ),
            ),
          ),
        ),
      );
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pumpAndSettle();
      expect(slider.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 60);
      expect(_filled(tester), isTrue);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(commits, [60]);
    });

    testWidgets('keeps stepping while a direction is held, within its range', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);

      await tester.sendKeyDownEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_shown(tester), 80);

      for (var press = 0; press < 5; press++) {
        await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      }
      await tester.pump();
      expect(_shown(tester), 100);
      expect(slider.hasPrimaryFocus, isTrue);
    });

    testWidgets('gives the value up on Back and keeps the focus', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(_shown(tester), 40);

      await _back(tester);
      await tester.pump();
      expect(_shown(tester), 50);
      expect(_filled(tester), isFalse);
      expect(slider.hasPrimaryFocus, isTrue);
      expect(commits, isEmpty);
    });

    testWidgets('gives the value up and moves on with up and down', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(below.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 50);
      expect(commits, isEmpty);
    });

    testWidgets('gives the value up when it loses the focus', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form());
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_shown(tester), 60);

      above.requestFocus();
      await tester.pump();
      expect(_shown(tester), 50);
      expect(_filled(tester), isFalse);
      expect(commits, isEmpty);
    });

    testWidgets('gives the value up when what it belongs to changes', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form(resetKey: 'first'));
      await tester.pump();
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_shown(tester), 60);

      await tester.pumpWidget(form(resetKey: 'second'));
      await tester.pump();
      expect(_shown(tester), 50);
      expect(_filled(tester), isFalse);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(commits, isEmpty);
    });

    testWidgets('gives the value up when Play/Pause is taken, and starts '
        'anew on the next Select', (tester) async {
      debugIsTvOS = true;
      var toggles = 0;
      playPause = (_) {
        toggles += 1;
        return true;
      };
      await tester.pumpWidget(form());
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_shown(tester), 60);

      await tester.sendKeyEvent(LogicalKeyboardKey.mediaPlayPause);
      await tester.pump();
      expect(toggles, 1);
      expect(_filled(tester), isFalse);
      expect(_shown(tester), 50);
      expect(slider.hasPrimaryFocus, isTrue);

      // Select starts over from the value of the slider, and sends nothing.
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(_filled(tester), isTrue);
      expect(_shown(tester), 50);
      expect(commits, isEmpty);
    });

    testWidgets('keeps the value when Play/Pause has nothing to play', (
      tester,
    ) async {
      debugIsTvOS = true;
      playPause = (_) => false;
      await tester.pumpWidget(form());
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();

      await tester.sendKeyEvent(LogicalKeyboardKey.mediaPlayPause);
      await tester.pump();
      expect(_filled(tester), isTrue);
      expect(_shown(tester), 60);
    });

    testWidgets('gives the value up when the app leaves the foreground while '
        'it keeps the focus', (tester) async {
      debugIsTvOS = true;
      addTearDown(
        () => tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        ),
      );
      await tester.pumpWidget(form());
      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_shown(tester), 60);

      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(slider.hasPrimaryFocus, isTrue);
      expect(_filled(tester), isFalse);
      expect(_shown(tester), 50);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(_filled(tester), isTrue);
      expect(commits, isEmpty);
    });

    testWidgets('that is vertical is adjusted with up and down', (
      tester,
    ) async {
      debugIsTvOS = true;
      await tester.pumpWidget(form(vertical: true));
      await tester.pump();
      await focusSlider(tester);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(below.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 50);

      await focusSlider(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.pump();
      expect(slider.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 60);

      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(after.hasPrimaryFocus, isTrue);
      expect(_shown(tester), 50);
      expect(commits, isEmpty);
    });

    testWidgets('is the plain slider without a remote', (tester) async {
      await tester.pumpWidget(form());
      await tester.pump();
      expect(
        find.descendant(
          of: find.byType(DirectionalSlider),
          matching: find.byType(ExcludeFocus),
        ),
        findsNothing,
      );
      await tester.tapAt(
        tester.getTopLeft(find.byType(Slider)) + const Offset(60, 20),
      );
      await tester.pump();
      // The tap went to the slider's own callback.
      expect(commits, hasLength(1));
    });
  });

  group('the seek bar with a remote', () {
    late FocusNode seek;
    late List<double> seeks;

    setUp(() {
      seeks = [];
    });

    Widget bar({
      double progressSeconds = 60,
      double duration = 200,
      Object? track = 'first',
      PlaybackStatusState? Function()? status,
    }) => _app(
      Center(
        child: SizedBox(
          width: 360,
          child: SeekBar(
            progressSeconds: progressSeconds,
            progressPercentage: duration > 0 ? progressSeconds / duration : 0,
            duration: duration,
            canSeek: true,
            track: track,
            status: status ?? () => null,
            seekTo: (seconds, status) {
              seeks.add(seconds);
              return true;
            },
            builder: (context, slider, shownSeconds) => Column(
              mainAxisSize: MainAxisSize.min,
              children: [slider, Text(formatTime(shownSeconds))],
            ),
          ),
        ),
      ),
    );

    Future<void> start(WidgetTester tester, Widget widget) async {
      debugIsTvOS = true;
      await tester.pumpWidget(widget);
      await tester.pump();
      seek = FocusManager.instance.primaryFocus!;
      expect(
        find.descendant(
          of: find.byType(DirectionalSlider),
          matching: find.byWidget(seek.context!.widget),
        ),
        findsOneWidget,
      );
    }

    testWidgets('seeks once, by ten seconds a press, when confirmed', (
      tester,
    ) async {
      await start(tester, bar());
      expect(find.text(formatTime(60)), findsOneWidget);

      // A direction on the bar that is only focused changes nothing.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(find.text(formatTime(60)), findsOneWidget);
      expect(seeks, isEmpty);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(find.text(formatTime(80)), findsOneWidget);
      expect(seeks, isEmpty);

      // The track plays on meanwhile, and the chosen position stays.
      await tester.pumpWidget(bar(progressSeconds: 63));
      await tester.pump();
      expect(find.text(formatTime(80)), findsOneWidget);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(seeks, hasLength(1));
      expect(seeks.single, closeTo(80, 0.001));
      expect(find.text(formatTime(63)), findsOneWidget);
    });

    testWidgets('seeks to where choosing started when that is chosen again, '
        'as the track has played on', (tester) async {
      await start(tester, bar());
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(find.text(formatTime(70)), findsOneWidget);

      await tester.pumpWidget(bar(progressSeconds: 68));
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(find.text(formatTime(60)), findsOneWidget);

      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(seeks, hasLength(1));
      expect(seeks.single, closeTo(60, 0.001));
    });

    testWidgets('cannot be adjusted while the length of the track is not '
        'known', (tester) async {
      debugIsTvOS = true;
      await tester.pumpWidget(bar(progressSeconds: 0, duration: 0));
      await tester.pump();
      expect(FocusManager.instance.primaryFocus, isA<FocusScopeNode>());
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(_filled(tester), isFalse);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(seeks, isEmpty);

      // Once it is known, the bar is a control like before.
      await tester.pumpWidget(bar(progressSeconds: 60));
      await tester.pumpAndSettle();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(_filled(tester), isTrue);
    });

    testWidgets('that is taken away while a position is chosen leaves its '
        'owner alone', (tester) async {
      await start(tester, bar());
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();

      await tester.pumpWidget(_app(const SizedBox()));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(seeks, isEmpty);
    });

    testWidgets('gives the position up when the track changes', (tester) async {
      await start(tester, bar());
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
      await tester.pump();
      expect(find.text(formatTime(70)), findsOneWidget);

      await tester.pumpWidget(bar(progressSeconds: 2, track: 'second'));
      await tester.pump();
      await tester.pump();
      expect(find.text(formatTime(2)), findsOneWidget);

      // Select now starts over, and sends nothing.
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(seeks, isEmpty);
    });

    group('checks what is playing when the position is confirmed, which '
        'can be before the bar is built again:', () {
      late PlaybackStatusState playing;

      setUp(() {
        playing = PlaybackStatusState(
          state: PlaybackState.playing,
          ready: true,
          progressSeconds: 60,
          progressPercentage: 0.3,
          duration: 200,
          index: 0,
          item: 'first',
          libPath: '/music',
        );
      });

      /// Chooses a position 20 seconds on from the 60 the track is at.
      Future<void> choose(WidgetTester tester) async {
        await start(tester, bar(status: () => playing));
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
        await tester.sendKeyEvent(LogicalKeyboardKey.arrowRight);
        await tester.pump();
        expect(find.text(formatTime(80)), findsOneWidget);
      }

      testWidgets('the same track gets the position', (tester) async {
        await choose(tester);
        playing.progressSeconds = 64;
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(seeks, hasLength(1));
        expect(seeks.single, closeTo(80, 0.001));
      });

      testWidgets('the next track does not', (tester) async {
        await choose(tester);
        playing
          ..item = 'second'
          ..index = 1
          ..progressSeconds = 0
          ..progressPercentage = 0;
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(seeks, isEmpty);

        // Select on the bar of the next track starts over.
        await tester.pumpWidget(
          bar(progressSeconds: 0, track: 'second', status: () => playing),
        );
        await tester.pump();
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        await tester.pump();
        expect(_filled(tester), isTrue);
        expect(seeks, isEmpty);
      });

      testWidgets('the same place in the queue of another library does not', (
        tester,
      ) async {
        await choose(tester);
        playing.libPath = '/other';
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(seeks, isEmpty);
      });

      testWidgets('a track that turns out shorter gets its end at most', (
        tester,
      ) async {
        await choose(tester);
        playing.duration = 70;
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(seeks, [70]);
      });

      testWidgets('a track whose length is no longer known gets none', (
        tester,
      ) async {
        await choose(tester);
        playing.duration = 0;
        await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        expect(seeks, isEmpty);
      });
    });

    testWidgets('gives the position up on Back', (tester) async {
      await start(tester, bar());
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowLeft);
      await tester.pump();
      expect(find.text(formatTime(50)), findsOneWidget);

      await _back(tester);
      await tester.pump();
      expect(find.text(formatTime(60)), findsOneWidget);
      expect(seeks, isEmpty);
      expect(identical(FocusManager.instance.primaryFocus, seek), isTrue);
    });
  });
}
