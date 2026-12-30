import 'dart:async';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../widgets/visualizer/engine/tier_frame_pace.dart';

RustSignalPack<PlaybackStatus> _status(
  double progress, {
  PlaybackState state = PlaybackState.playing,
  PlaybackMode mode = PlaybackMode.sequential,
  String? coverArtPath = '/cover/a.jpg',
}) => RustSignalPack(
  PlaybackStatus(
    sessionId: 'local',
    state: state,
    progressSeconds: progress,
    progressPercentage: progress / 100,
    duration: 100,
    playbackMode: mode,
    coverArtPath: coverArtPath,
    ready: true,
    buffering: false,
    libPath: '/music',
  ),
  Uint8List(0),
);

void main() {
  testWidgets(
    'positionOnly updates do not rebuild Selector watching non-progress fields',
    (tester) async {
      final messages = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages.close);
      final provider = PlaybackStatusProvider(statusStream: messages.stream);
      addTearDown(provider.dispose);

      var nonProgressBuilds = 0;
      var progressBuilds = 0;

      await tester.pumpWidget(
        ChangeNotifierProvider<PlaybackStatusProvider>.value(
          value: provider,
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: Column(
              children: [
                Selector<
                  PlaybackStatusProvider,
                  ({
                    String? coverArtPath,
                    PlaybackMode? mode,
                    PlaybackState state,
                  })
                >(
                  selector: (_, p) => (
                    coverArtPath: p.playbackStatus.coverArtPath,
                    mode: p.playbackStatus.playbackMode,
                    state: p.playbackStatus.state,
                  ),
                  builder: (_, data, _) {
                    nonProgressBuilds++;
                    return Text(
                      '${data.state}:${data.mode}:${data.coverArtPath}',
                    );
                  },
                ),
                ValueListenableBuilder<
                  ({double progressSeconds, double progressPercentage})
                >(
                  valueListenable: provider.progressNotifier,
                  builder: (_, progress, _) {
                    progressBuilds++;
                    return Text('${progress.progressSeconds}');
                  },
                ),
              ],
            ),
          ),
        ),
      );

      expect(nonProgressBuilds, 1);
      expect(progressBuilds, 1);

      messages.add(_status(1.0));
      await tester.pump();
      expect(nonProgressBuilds, 2);
      expect(progressBuilds, 2);

      // Pure position updates must not rebuild non-progress selectors.
      for (var i = 1; i <= 5; i++) {
        messages.add(_status(1.0 + i * 0.1));
        await tester.pump();
      }
      expect(nonProgressBuilds, 2);
      expect(progressBuilds, 7);

      // Non-progress field change must still rebuild the selector.
      messages.add(_status(1.5, mode: PlaybackMode.repeatOne));
      await tester.pump();
      expect(nonProgressBuilds, 3);
      expect(progressBuilds, 7);
    },
  );

  testWidgets(
    'disposing PlaybackStatusProvider with pending frame or timer does not throw',
    (tester) async {
      final binding = tester.binding;
      Duration now() =>
          Duration(microseconds: binding.clock.now().microsecondsSinceEpoch);
      final pace = TierFramePace(clock: now);
      final messages = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages.close);
      final provider = PlaybackStatusProvider(
        statusStream: messages.stream,
        framePace: pace,
      );
      var notifications = 0;
      provider.addListener(() => notifications++);

      // Pending frame callback disposed before frame pumps.
      messages.add(_status(1.0));
      expect(binding.hasScheduledFrame, isTrue);
      provider.dispose();
      await tester.pump();
      expect(notifications, 0);

      // Pending position timer disposed before timer fires.
      final messages2 = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages2.close);
      final provider2 = PlaybackStatusProvider(
        statusStream: messages2.stream,
        framePace: pace,
      );
      var notifications2 = 0;
      provider2.addListener(() => notifications2++);

      pace.due(now(), 20);
      final wait = pace.sleep(20, 60)!;
      messages2.add(_status(2.0));
      provider2.dispose();
      await binding.delayed(wait + const Duration(milliseconds: 5));
      await tester.pump();
      expect(notifications2, 0);
    },
  );

  testWidgets(
    'buffering-only change notifies and stopped with same libPath clears buffering',
    (tester) async {
      final messages = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages.close);
      final provider = PlaybackStatusProvider(statusStream: messages.stream);
      addTearDown(provider.dispose);
      var notifications = 0;
      provider.addListener(() => notifications++);

      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.playing,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: false,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 1);
      expect(provider.playbackStatus.buffering, isFalse);

      // Buffering-only flip triggers notifyListeners().
      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.playing,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: true,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 2);
      expect(provider.playbackStatus.buffering, isTrue);

      // Transitioning to stopped on the same libPath clears buffering to false.
      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.stopped,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: false,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 3);
      expect(provider.playbackStatus.state, PlaybackState.stopped);
      expect(provider.playbackStatus.buffering, isFalse);

      // Repeated stopped status with same libPath must not emit spurious notifications.
      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.stopped,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: false,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 3);

      // Repeated stopped status with buffering: true and same libPath must not notify.
      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.stopped,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: true,
            libPath: '/music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 3);
      expect(provider.playbackStatus.buffering, isFalse);

      // Stopped status with buffering: true and a different libPath still clamps buffering to false.
      messages.add(
        RustSignalPack(
          PlaybackStatus(
            sessionId: 'local',
            state: PlaybackState.stopped,
            progressSeconds: 10,
            progressPercentage: 0.1,
            duration: 100,
            playbackMode: PlaybackMode.sequential,
            ready: true,
            buffering: true,
            libPath: '/other-music',
          ),
          Uint8List(0),
        ),
      );
      await tester.pump();
      expect(notifications, 4);
      expect(provider.playbackStatus.state, PlaybackState.stopped);
      expect(provider.playbackStatus.libPath, '/other-music');
      expect(provider.playbackStatus.buffering, isFalse);
    },
  );
}
