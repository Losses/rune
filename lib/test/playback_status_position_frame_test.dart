import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';

import '../bindings/bindings.dart';
import '../providers/status.dart';
import '../widgets/visualizer/engine/tier_frame_pace.dart';

/// A status of a track playing [progress] seconds in.
RustSignalPack<PlaybackStatus> _status(
  double progress, {
  PlaybackState state = PlaybackState.playing,
}) => RustSignalPack(
  PlaybackStatus(
    sessionId: 'local',
    state: state,
    progressSeconds: progress,
    progressPercentage: progress / 100,
    duration: 100,
    playbackMode: PlaybackMode.sequential,
    ready: true,
    buffering: false,
    libPath: '/music',
  ),
  Uint8List(0),
);

void main() {
  // On T0 the visualizer and the spectrum draw every third refresh and sleep
  // in between. The position arrives ten times a second; asked for at once,
  // its frame fell between theirs, a frame more for the GPU of a Radxa ZERO 3
  // to draw.
  testWidgets('a new position waits for the frame the sleeping tickers wake '
      'for; a new state does not', (tester) async {
    final binding = tester.binding;
    Duration now() =>
        Duration(microseconds: binding.clock.now().microsecondsSinceEpoch);
    final pace = TierFramePace(clock: now);
    final messages = StreamController<RustSignalPack<PlaybackStatus>>(
      sync: true,
    );
    addTearDown(messages.close);
    final status = PlaybackStatusProvider(
      statusStream: messages.stream,
      framePace: pace,
    );
    addTearDown(status.dispose);
    var notified = 0;
    var progressNotified = 0;
    status.addListener(() => notified++);

    // With no progress listener attached, positionOnly updates schedule zero
    // frames and never wake general PlaybackStatusProvider listeners.
    messages.add(_status(1));
    expect(binding.hasScheduledFrame, isTrue);
    await tester.pump();
    expect(notified, 1);

    messages.add(_status(1.05));
    expect(binding.hasScheduledFrame, isFalse);
    expect(notified, 1);
    expect(status.playbackStatus.progressSeconds, 1.05);

    // Attach a progress listener: position updates flow only to progressNotifier.
    status.progressNotifier.addListener(() => progressNotified++);
    messages.add(_status(1.1));
    await tester.pump();
    expect(notified, 1);
    expect(progressNotified, 1);

    // A ticker drew at 20 fps and sleeps until just after the second refresh
    // from now on a 60 Hz screen (TierFramePace.sleep).
    pace.due(now(), 20);
    final wait = pace.sleep(20, 60)!;
    expect(wait, const Duration(microseconds: 2 * 16667 + 500));

    messages.add(_status(1.2));
    messages.add(_status(1.3));
    await binding.delayed(wait - const Duration(milliseconds: 1));
    expect(progressNotified, 1);
    await binding.delayed(const Duration(milliseconds: 1));
    expect(progressNotified, 2);
    await tester.pump();
    expect(notified, 1);
    expect(status.playbackStatus.progressSeconds, 1.3);

    // A pause while the ticker sleeps draws at once, its position with it.
    await binding.delayed(const Duration(milliseconds: 11));
    expect(pace.due(now(), 20), isTrue);
    expect(pace.sleep(20, 60), isNotNull);
    messages.add(_status(1.4));
    expect(binding.hasScheduledFrame, isFalse);
    messages.add(_status(1.4, state: PlaybackState.paused));
    expect(binding.hasScheduledFrame, isTrue);
    await tester.pump();
    expect(notified, 2);
    expect(status.playbackStatus.state, PlaybackState.paused);

    // The timer the position set was dropped with the frame it waited for.
    await binding.delayed(const Duration(milliseconds: 50));
    expect(binding.hasScheduledFrame, isFalse);
    expect(notified, 2);
    expect(progressNotified, 3);
  });
}
