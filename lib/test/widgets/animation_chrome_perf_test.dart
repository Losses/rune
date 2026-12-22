import 'dart:async';
import 'dart:math';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import '../../widgets/assistant/assistant_bellamy.dart';
import '../../widgets/assistant/assistant_renderer.dart';
import '../../widgets/ax_reveal/utils/reveal_config.dart';
import '../../widgets/ax_reveal/utils/reveal_effect_painter.dart';
import '../../widgets/playback_controller/cover_art_disk.dart';
import '../../widgets/tile/cover_art.dart';

class _TestStatus extends ChangeNotifier implements PlaybackStatusProvider {
  @override
  final playbackStatus = PlaybackStatusState();

  @override
  bool get notReady => false;

  void setPlaying(PlaybackState state) {
    playbackStatus.state = state;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

CharacterFrameSignal _visibleFrame({
  bool visible = true,
  List<double> blocks = const [0.1, 0.2],
}) => CharacterFrameSignal(
  character: 'Bellamy',
  x: 0,
  y: 0,
  hx: 0,
  hy: 0,
  flags: 0,
  ears: const [0, 0],
  spin: 0,
  left: 0,
  top: 0,
  facing: -1,
  state: CharacterState.idle,
  visible: visible,
  idleOn: true,
  blocks: blocks,
  jumps: const [],
);

Character _character({
  required Stream<CharacterEvent> events,
  required Stream<CharacterFrameSignal> frames,
}) => Character.withStreams(
  'Bellamy',
  send: (command) async =>
      CharacterCommandResponse(character: 'Bellamy', requestId: null),
  status: () async => throw StateError('unused'),
  events: events,
  frames: frames,
);

void main() {
  test(
    'RevealEffectPainter paints cleanly with rounded and zero borderRadius',
    () {
      for (final radius in [BorderRadius.circular(8), BorderRadius.zero]) {
        final painter = RevealEffectPainter(
          mousePosition: const Offset(40, 20),
          mouseDownPosition: const Offset(35, 18),
          logicFrame: 0.5,
          config: RevealConfig(
            borderRadius: radius,
            borderWidth: 2,
            diffuse: true,
            hoverLight: true,
            pressAnimation: true,
          ),
        );

        final recorder = ui.PictureRecorder();
        final canvas = Canvas(recorder);
        painter.paint(canvas, const Size(120, 48));
        final picture = recorder.endRecording();
        picture.dispose();
      }
    },
  );

  testWidgets(
    'AssistantCharacterView stops ticker when hidden and starts when shown',
    (tester) async {
      final events = StreamController<CharacterEvent>();
      final frames = StreamController<CharacterFrameSignal>();
      addTearDown(events.close);
      addTearDown(frames.close);
      final skin = ValueNotifier(kBellamyClassicSkin);
      addTearDown(skin.dispose);
      final character = _character(
        events: events.stream,
        frames: frames.stream,
      );

      await tester.pumpWidget(
        MediaQuery(
          data: const MediaQueryData(devicePixelRatio: 1),
          child: SizedBox(
            width: 240,
            height: 220,
            child: AssistantCharacterView(character: character, skin: skin),
          ),
        ),
      );

      // No visible frames yet -> after presence fade-in completes, no frames are scheduled.
      await tester.pumpAndSettle();
      expect(tester.binding.hasScheduledFrame, isFalse);

      // Visible frame arrives -> ticker starts.
      frames.add(_visibleFrame(visible: true, blocks: const [0.1, 0.2]));
      await tester.pump();
      expect(tester.binding.hasScheduledFrame, isTrue);

      // Hide completes -> ticker stops.
      events.add(const CharacterEventHide());
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<FadeTransition>(find.byType(FadeTransition))
            .opacity
            .value,
        0.0,
      );
      expect(tester.binding.hasScheduledFrame, isFalse);

      // Show arrives -> ticker restarts.
      events.add(const CharacterEventShow());
      await tester.pump();
      expect(tester.binding.hasScheduledFrame, isTrue);

      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets(
    'CoverArtDisk spins without rebuilding CoverArt child on tick frames',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(800, 320);
      addTearDown(tester.view.reset);

      final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
      final responsive = ResponsiveProvider(sizes, () async => null);
      final status = _TestStatus()
        ..playbackStatus.state = PlaybackState.playing;
      addTearDown(sizes.dispose);
      addTearDown(responsive.dispose);
      addTearDown(status.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: sizes),
            ChangeNotifierProvider.value(value: responsive),
            ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
          ],
          child: FluentTheme(
            data: FluentThemeData(),
            child: const Directionality(
              textDirection: TextDirection.ltr,
              child: Stack(children: [CoverArtDisk()]),
            ),
          ),
        ),
      );

      await tester.pump();
      final initialCoverArt = tester.widget<CoverArt>(find.byType(CoverArt));
      double angle() {
        // CoverArtDisk wraps its Stack in an outer translate/scale Transform
        // (index 0); the inner Transform.rotate is index 1 (before any
        // descendant Transforms inside diskChild such as AxPressure).
        final transform = tester
            .widget<Transform>(
              find
                  .descendant(
                    of: find.byType(CoverArtDisk),
                    matching: find.byType(Transform),
                  )
                  .at(1),
            )
            .transform;
        return atan2(transform.entry(1, 0), transform.entry(0, 0));
      }

      final initialAngle = angle();
      for (var i = 0; i < 20; i++) {
        await tester.pump(const Duration(milliseconds: 16));
      }

      final afterCoverArt = tester.widget<CoverArt>(find.byType(CoverArt));
      expect(identical(initialCoverArt, afterCoverArt), isTrue);
      expect(angle(), isNot(closeTo(initialAngle, 1e-4)));

      await tester.pumpWidget(const SizedBox());
    },
  );
}
