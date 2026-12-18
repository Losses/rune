import 'package:flutter_test/flutter_test.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/playback_controller/fft_visualize.dart';
import 'package:rune/widgets/visualizer/engine/tier_frame_pace.dart';

/// The vsync time of frame [i] of a 60 Hz screen.
Duration _frame(int i) => Duration(microseconds: i * 16667);

/// The frames out of [count] of a 60 Hz screen that a spectrum repaints on,
/// with the ticks each repaint returned.
List<(int, int)> _repaints(int? targetFps, int count) {
  final pace = SpectrumPace(TierFramePace());
  final repaints = <(int, int)>[];
  for (var i = 0; i < count; i++) {
    final ticks = pace.tick(_frame(i), targetFps);
    if (ticks != null) repaints.add((i, ticks));
  }
  return repaints;
}

void main() {
  test('on a 60 Hz screen the spectrum repaints every second frame on T0', () {
    expect(_repaints(TierProfile.t0Profile.targetFps, 10), [
      (0, 1),
      (2, 2),
      (4, 2),
      (6, 2),
      (8, 2),
    ]);
  });

  test('on a 60 Hz screen a 20 fps target repaints every third frame', () {
    expect(_repaints(20, 10), [
      (0, 1),
      (3, 3),
      (6, 3),
      (9, 3),
    ]);
  });

  test('on a 60 Hz screen the spectrum repaints every second frame on T1', () {
    expect(_repaints(TierProfile.t1Profile.targetFps, 7), [
      (0, 1),
      (2, 2),
      (4, 2),
      (6, 2),
    ]);
  });

  // The ticker sleeps between repaints (TierTickerSleep): the frames in
  // between never tick, and the bars still move as far.
  test('a spectrum that slept between repaints moves its bars as far', () {
    final pace = SpectrumPace(TierFramePace());
    expect(
      [
        for (final i in [0, 3, 6, 9]) pace.tick(_frame(i), 20),
      ],
      [1, 3, 3, 3],
    );
    final on120Hz = SpectrumPace(TierFramePace());
    Duration at120(int i) => Duration(microseconds: i * 8333);
    expect(
      [
        for (final i in [0, 6, 12]) on120Hz.tick(at120(i), 20, 120),
      ],
      [1, 6, 6],
    );
  });

  test('on T2 and T3 every tick repaints', () {
    expect(_repaints(null, 4), [(0, 1), (1, 1), (2, 1), (3, 1)]);
  });

  // The visualizer asks the pace first in a frame (its ticker started first)
  // or the spectrum does; either way both draw on the same frames.
  test('the spectrum repaints on the frames the visualizer draws on', () {
    for (final visualizerFirst in [true, false]) {
      final frames = TierFramePace();
      final spectrum = SpectrumPace(frames);
      const fps = 20;
      final drawn = <int>[];
      final repainted = <int>[];
      for (var i = 0; i < 30; i++) {
        // The spectrum starts on a later frame than the visualizer.
        final spectrumOn = i >= 4;
        if (visualizerFirst && frames.due(_frame(i), fps)) drawn.add(i);
        if (spectrumOn && spectrum.tick(_frame(i), fps) != null) {
          repainted.add(i);
        }
        if (!visualizerFirst && frames.due(_frame(i), fps)) drawn.add(i);
      }
      expect(repainted, drawn.where((i) => i >= 4).toList());
    }
  });

  test('one repaint after n ticks moves the bars as n repaints would', () {
    for (final step in [0.2, 0.08]) {
      expect(spectrumStep(step, 1), step);
      for (final ticks in [2, 3]) {
        var bar = 0.0;
        for (var i = 0; i < ticks; i++) {
          bar += (1.0 - bar) * step;
        }
        expect(spectrumStep(step, ticks), closeTo(bar, 1e-12));
      }
    }
  });
}
