import 'dart:async';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_lab.dart';
import '../../screens/cover_wall/widgets/cover_art_page_progress_bar.dart';
import '../../widgets/playback_controller/conrtoller_progress_bar.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';

class _Controller extends ChangeNotifier implements PlaybackControllerProvider {
  @override
  List<ControllerEntry> availableEntries(BuildContext context) => const [];

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool strictOrientation = true]) =>
      false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Lab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  bool get enabled => false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  testWidgets(
    'time labels skip rebuilds within the same integer second and update on boundaries',
    (tester) async {
      final messages =
          StreamController<RustSignalPack<PlaybackStatus>>.broadcast(
            sync: true,
          );
      addTearDown(messages.close);
      final status = PlaybackStatusProvider(statusStream: messages.stream);
      addTearDown(status.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: status),
            ChangeNotifierProvider<ResponsiveProvider>(
              create: (_) => _Responsive(),
            ),
            ChangeNotifierProvider<PlaybackControllerProvider>(
              create: (_) => _Controller(),
            ),
            ChangeNotifierProvider<VisualizerLabProvider>(
              create: (_) => _Lab(),
            ),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: const Center(
              child: SizedBox(
                width: 360,
                height: 120,
                child: CoverArtPageProgressBar(
                  shadows: [
                    Shadow(blurRadius: 12),
                    Shadow(blurRadius: 24),
                  ],
                ),
              ),
            ),
          ),
        ),
      );

      Future<void> deliver({
        required double progressSeconds,
        required double duration,
      }) async {
        messages.add(
          RustSignalPack(
            PlaybackStatus(
              sessionId: 'local',
              state: PlaybackState.playing,
              progressSeconds: progressSeconds,
              progressPercentage: progressSeconds / duration,
              duration: duration,
              playbackMode: PlaybackMode.sequential,
              ready: true,
              buffering: false,
              libPath: '/music',
            ),
            Uint8List(0),
          ),
        );
        await tester.pump();
      }

      await deliver(progressSeconds: 3.1, duration: 10.0);
      expect(find.text('00:03'), findsOneWidget);
      expect(find.text('-00:06'), findsOneWidget);

      final initialElapsed = tester.widget<Text>(find.text('00:03'));
      final initialRemaining = tester.widget<Text>(find.text('-00:06'));

      // Sub-second ticks within the same integer second (3.1 -> 3.9,
      // remaining 6.9 -> 6.1) must not rebuild the time-label Text widgets.
      for (final p in [3.2, 3.4, 3.6, 3.8, 3.9]) {
        await deliver(progressSeconds: p, duration: 10.0);
        expect(
          identical(tester.widget<Text>(find.text('00:03')), initialElapsed),
          isTrue,
        );
        expect(
          identical(tester.widget<Text>(find.text('-00:06')), initialRemaining),
          isTrue,
        );
      }

      // Crossing the integer-second boundary updates both labels.
      await deliver(progressSeconds: 4.0, duration: 10.0);
      expect(find.text('00:04'), findsOneWidget);
      expect(find.text('-00:06'), findsOneWidget);

      await deliver(progressSeconds: 4.1, duration: 10.0);
      expect(find.text('00:04'), findsOneWidget);
      expect(find.text('-00:05'), findsOneWidget);

      // Duration change updates remaining time even at same progressSeconds.
      await deliver(progressSeconds: 4.1, duration: 15.0);
      expect(find.text('00:04'), findsOneWidget);
      expect(find.text('-00:10'), findsOneWidget);

      // The time-label Row is not wrapped in an extra RepaintBoundary inside
      // CoverArtPageProgressBar so it does not create a composited overlay
      // texture over the gradient shader.
      final timeRow = find.ancestor(
        of: find.text('00:04'),
        matching: find.byType(Row),
      );
      expect(
        find.descendant(
          of: find.byType(CoverArtPageProgressBar),
          matching: find.ancestor(
            of: timeRow,
            matching: find.byType(RepaintBoundary),
          ),
        ),
        findsNothing,
      );
    },
  );

  testWidgets(
    'CoverArtPageProgressBar forwards isBuffering and bufferingLabel',
    (tester) async {
      final messages = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages.close);
      final provider = PlaybackStatusProvider(statusStream: messages.stream);
      addTearDown(provider.dispose);

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider.value(value: provider),
            ChangeNotifierProvider<ResponsiveProvider>(
              create: (_) => _Responsive(),
            ),
            ChangeNotifierProvider<PlaybackControllerProvider>(
              create: (_) => _Controller(),
            ),
            ChangeNotifierProvider<VisualizerLabProvider>(
              create: (_) => _Lab(),
            ),
          ],
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: const Center(
              child: SizedBox(
                width: 360,
                height: 120,
                child: CoverArtPageProgressBar(
                  shadows: [Shadow(blurRadius: 12)],
                ),
              ),
            ),
          ),
        ),
      );

      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.playing,
            progressSeconds: 12.0,
            progressPercentage: 0.2,
            duration: 60.0,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: true,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();

      final slider = tester.widget<ControllerProgressSlider>(
        find.byType(ControllerProgressSlider),
      );
      expect(slider.isBuffering, isTrue);

      final semantics = tester.widget<ProgressSliderSemantics>(
        find.byType(ProgressSliderSemantics),
      );
      expect(semantics.isBuffering, isTrue);
      expect(semantics.bufferingLabel, isNotEmpty);
    },
  );
}
