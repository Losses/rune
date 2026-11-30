import 'package:flutter_test/flutter_test.dart';
import 'package:rune/providers/visualizer_tier.dart';
import 'package:rune/widgets/playback_controller/fft_visualize.dart';

/// The ticks a [SpectrumPace] repaints on over [count] ticks of a 60 Hz
/// screen, with what each returned.
List<(int, int)> _repaints(int? targetFps, int count) {
  final pace = SpectrumPace();
  final repaints = <(int, int)>[];
  for (var i = 0; i < count; i++) {
    final ticks = pace.tick(Duration(microseconds: i * 16667), targetFps);
    if (ticks != null) repaints.add((i, ticks));
  }
  return repaints;
}

void main() {
  test('on a 60 Hz screen the spectrum repaints every third tick on T0', () {
    expect(_repaints(TierProfile.t0Profile.targetFps, 10), [
      (0, 1),
      (3, 3),
      (6, 3),
      (9, 3),
    ]);
  });

  test('on a 60 Hz screen the spectrum repaints every second tick on T1', () {
    expect(_repaints(TierProfile.t1Profile.targetFps, 7), [
      (0, 1),
      (2, 2),
      (4, 2),
      (6, 2),
    ]);
  });

  test('on T2 and T3 every tick repaints', () {
    expect(_repaints(null, 4), [(0, 1), (1, 1), (2, 1), (3, 1)]);
  });

  test('a ticker started again repaints on its first tick', () {
    final pace = SpectrumPace();
    const fps = 24;
    expect(pace.tick(Duration.zero, fps), 1);
    expect(pace.tick(const Duration(milliseconds: 17), fps), isNull);
    pace.reset();
    expect(pace.tick(Duration.zero, fps), 1);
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
