import 'dart:math';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bincode/bincode.dart';
import '../../bindings/signals/signals.dart';
import '../../widgets/playback_controller/fft_visualize.dart';
import '../../widgets/visualizer/engine/tier_frame_pace.dart';

const _width = 640.0, _height = 160.0;
// Room around the bars' box, so the glow that spills out of it is compared too.
const _margin = 48.0;
const _color = Color(0xFF0078D4);

/// What the spectrum drew before its glow became a shader: solid bars as wide
/// as a band, under a blur of 12 and an opacity of 0.87.
///
/// The bars are one path. The app drew each as a line of its own, and where
/// two narrow bars share a pixel, blending their partial coverage one after
/// the other loses some of it: 512 bars over 640 pixels lost 12% of the glow,
/// in seams up to 31 levels darker. One path covers each pixel by the bars'
/// true area, which the shaders work out.
class _Bars extends CustomPainter {
  _Bars(this.values);

  final List<double> values;

  @override
  void paint(Canvas canvas, Size size) {
    final barWidth = size.width / values.length;
    final midY = size.height / 2;
    final bars = Path();
    for (int i = 0; i < values.length; i++) {
      final y = values[i] * size.height / 2;
      bars.addRect(
        Rect.fromLTRB(
          (i - 0.5) * barWidth,
          midY - y,
          (i + 0.5) * barWidth,
          midY + y,
        ),
      );
    }
    canvas.drawPath(bars, Paint()..color = _color);
  }

  @override
  bool shouldRepaint(_Bars oldDelegate) => true;
}

Widget _framed(Key key, Widget bars, {double height = _height}) =>
    Directionality(
      textDirection: TextDirection.ltr,
      child: Align(
        alignment: Alignment.topLeft,
        child: RepaintBoundary(
          key: key,
          child: SizedBox(
            width: _width + 2 * _margin,
            height: height + 2 * _margin,
            child: Padding(padding: const EdgeInsets.all(_margin), child: bars),
          ),
        ),
      ),
    );

/// The old glow: [_Bars] under the blur filter and the opacity layer.
Widget _blurredBars(List<double> values) => Opacity(
  opacity: SpectrumGlow.glowOpacity,
  child: ImageFiltered(
    imageFilter: ui.ImageFilter.blur(
      sigmaX: SpectrumGlow.blurSigma,
      sigmaY: SpectrumGlow.blurSigma,
    ),
    child: CustomPaint(painter: _Bars(values)),
  ),
);

typedef _Glows = SpectrumGlow Function();

/// Loads the glow's shader, and gives glows that draw with it.
Future<_Glows> _glows(WidgetTester tester) async {
  final program = (await tester.runAsync(
    () => ui.FragmentProgram.fromAsset('lib/shaders/spectrum_glow.frag'),
  ))!;
  return () => SpectrumGlow(program.fragmentShader());
}

Future<Uint8List> _pixels(WidgetTester tester, Key key) async {
  final boundary =
      tester.renderObject(find.byKey(key)) as RenderRepaintBoundary;
  return (await tester.runAsync(() async {
    final image = await boundary.toImage();
    final data = await image.toByteData();
    image.dispose();
    return data!.buffer.asUint8List();
  }))!;
}

typedef _Difference = ({int largest, double overTwo, int lost});

/// How [after] differs from [before]: the largest difference of any channel,
/// the share of pixels that differ by more than 2, and how many pixels where
/// [before] shows the glow (alpha 2 or more) [after] leaves empty.
_Difference _compare(Uint8List before, Uint8List after) {
  var largest = 0, overTwo = 0, lost = 0;
  for (int p = 0; p < before.length; p += 4) {
    var pixel = 0;
    for (int c = 0; c < 4; c++) {
      pixel = max(pixel, (before[p + c] - after[p + c]).abs());
    }
    largest = max(largest, pixel);
    if (pixel > 2) overTwo++;
    if (before[p + 3] >= 2 && after[p + 3] == 0) lost++;
  }
  return (largest: largest, overTwo: overTwo / (before.length / 4), lost: lost);
}

/// 64 bands the way music fills them: tall at the bottom, falling off, rough.
List<double> _spectrum(int seed) {
  final random = Random(seed);
  return List.generate(
    64,
    (i) => (0.9 * exp(-i / 18) + 0.25 * random.nextDouble()).clamp(0.0, 1.0),
  );
}

/// Synthetic 512-band spectrum shaped like the former 512-point FFT output,
/// kept to exercise [SpectrumGlow] at its [SpectrumGlow.maxBars] limit:
/// mirrored magnitudes weighted by a Nuttall window and scaled to a peak of 1,
/// so that the outer bands stay near 0.
List<double> _playerSpectrum(int seed) {
  final random = Random(seed);
  final magnitudes = List.generate(
    257,
    (k) => exp(-k / 40) * (0.5 + random.nextDouble()),
  );
  final weighted = List.generate(512, (n) {
    final f = 2 * pi * n / 511;
    final window =
        0.355768 -
        0.487396 * cos(f) +
        0.144232 * cos(2 * f) -
        0.012604 * cos(3 * f);
    return magnitudes[n <= 256 ? n : 512 - n] * window;
  });
  final peak = weighted.reduce(max);
  return [for (final value in weighted) value / peak];
}

/// The share of a Gaussian of deviation 1 that lies below [z], with erf by
/// Abramowitz and Stegun 7.1.26 (error under 1.5e-7).
double _below(double z) {
  final x = z / sqrt2;
  final a = x.abs();
  final t = 1 / (1 + 0.3275911 * a);
  final erf =
      1 -
      (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t -
                      0.284496736) *
                  t +
              0.254829592) *
          t *
          exp(-a * a);
  return 0.5 + 0.5 * (x < 0 ? -erf : erf);
}

/// The glow's alpha in levels of 255 at ([x], [y]) in the bars' box, worked
/// out from what it is: the bars under a Gaussian blur of
/// [SpectrumGlow.blurSigma], faded to [SpectrumGlow.glowOpacity]. Bars more
/// than 5 deviations away across add under 3e-7 each and are left out.
double _exactAlpha(List<double> values, double x, double y) {
  const sigma = SpectrumGlow.blurSigma;
  const middle = _height / 2;
  final barWidth = _width / values.length;
  var glow = 0.0;
  for (var i = 0; i < values.length; i++) {
    final left = (i - 0.5) * barWidth;
    if (left + barWidth < x - 5 * sigma || left > x + 5 * sigma) continue;
    final h = values[i] * _height / 2;
    final across =
        _below((left + barWidth - x) / sigma) - _below((left - x) / sigma);
    final along =
        _below((middle + h - y) / sigma) - _below((middle - h - y) / sigma);
    glow += across * along;
  }
  return 255 * SpectrumGlow.glowOpacity * glow;
}

void main() {
  final cases = <String, List<double>>{
    'music': _spectrum(1),
    'other music': _spectrum(7),
    'the player\'s 512 bands': _playerSpectrum(1),
    'other 512 bands': _playerSpectrum(7),
    'bars reaching the box edges': List.generate(64, (i) => i.isEven ? 1.0 : 0),
    'a lone bar': List.generate(64, (i) => i == 20 ? 0.6 : 0),
    'quiet': List.generate(64, (i) => 0.04 * (i % 5)),
  };

  test('smoothSpectrumBars matches 1.0 60 Hz lerp and stays '
      'frame-rate independent across 60 Hz, 120 Hz, and T0', () {
    // Normal mode: moves by kSpectrumLerp per 60 Hz frame.
    final rising = [0.0];
    final falling = [1.0];
    expect(smoothSpectrumBars(rising, const [1.0], 1.0), isTrue);
    expect(smoothSpectrumBars(falling, const [0.0], 1.0), isTrue);
    expect(rising[0], closeTo(kSpectrumLerp, 1e-12));
    expect(1.0 - falling[0], closeTo(kSpectrumLerp, 1e-12));
    // Already equal / silent buffers report no change.
    expect(smoothSpectrumBars(const [0.0, 0.0], const [0.0, 0.0], 1.0), isFalse);
    expect(tanh(0.0), 0.0);

    // Mild mode: slower 60 Hz lerp matching 1.0's mild spectrum setting.
    final mildRising = [0.0];
    smoothSpectrumBars(mildRising, const [1.0], 1.0, mild: true);
    expect(mildRising[0], closeTo(kMildSpectrumLerp, 1e-12));
    expect(mildRising[0], lessThan(rising[0]));

    // Frame-rate independence: two 120 Hz steps (0.5 each) match one 60 Hz step.
    final at60Hz = [0.0, 1.0];
    final at120Hz = [0.0, 1.0];
    const target = [1.0, 0.0];
    smoothSpectrumBars(at60Hz, target, 1.0);
    smoothSpectrumBars(at120Hz, target, 0.5);
    smoothSpectrumBars(at120Hz, target, 0.5);
    expect(at120Hz[0], closeTo(at60Hz[0], 1e-12));
    expect(at120Hz[1], closeTo(at60Hz[1], 1e-12));

    // SpectrumPace normalizes wall-clock delta to 60 Hz frames on T2/T3 and T0.
    final pace60 = SpectrumPace(TierFramePace());
    pace60.tick(const Duration(microseconds: 0), null, 60);
    pace60.tick(const Duration(microseconds: 16667), null, 60);
    expect(pace60.lastDeltaFrames, closeTo(1.0, 1e-3));

    final pace120 = SpectrumPace(TierFramePace());
    pace120.tick(const Duration(microseconds: 0), null, 120);
    pace120.tick(const Duration(microseconds: 8333), null, 120);
    expect(pace120.lastDeltaFrames, closeTo(0.5, 1e-3));

    final pace120T0 = SpectrumPace(TierFramePace());
    pace120T0.tick(const Duration(microseconds: 0), 20, 120);
    pace120T0.tick(const Duration(microseconds: 50000), 20, 120);
    expect(pace120T0.lastDeltaFrames, closeTo(3.0, 1e-3));
  });

  test('smoothSpectrumBars typed fast paths match generic List<double> '
      'bit-for-bit', () {
    final targetF32 = Float32List.fromList([0.2, 0.9, 0.0, 0.55]);
    final targetF64 = Float64List.fromList([
      for (final v in targetF32) v,
    ]);
    final targetList = <double>[for (final v in targetF32) v];

    final currentFromF32 = Float64List.fromList([0.0, 0.5, 0.4, 0.55]);
    final currentFromF64 = Float64List.fromList([0.0, 0.5, 0.4, 0.55]);
    final currentGeneric = <double>[0.0, 0.5, 0.4, 0.55];

    expect(smoothSpectrumBars(currentFromF32, targetF32, 1.0), isTrue);
    expect(smoothSpectrumBars(currentFromF64, targetF64, 1.0), isTrue);
    expect(smoothSpectrumBars(currentGeneric, targetList, 1.0), isTrue);

    expect(currentFromF32, orderedEquals(currentGeneric));
    expect(currentFromF64, orderedEquals(currentGeneric));

    // Silent steady state reports no change on typed fast paths.
    final flat = Float64List(4);
    expect(smoothSpectrumBars(flat, Float32List(4), 1.0), isFalse);
    expect(smoothSpectrumBars(flat, Float64List(4), 1.0), isFalse);
  });

  testWidgets('the single-pass shader draws the glow the blurred, faded bars '
      'drew', (tester) async {
    final glows = await _glows(tester);
    final glow = glows();
    addTearDown(glow.dispose);
    final results = <String, _Difference>{};

    for (final MapEntry(key: name, value: values) in cases.entries) {
      const before = Key('before'), after = Key('after');
      final bars = FFTBars()..values = values;
      addTearDown(bars.dispose);

      await tester.pumpWidget(_framed(before, _blurredBars(values)));
      final drawn = await _pixels(tester, before);

      await tester.pumpWidget(
        _framed(after, CustomPaint(painter: FFTPainter(bars, _color, glow))),
      );
      final drawing = await _pixels(tester, after);

      results[name] = _compare(drawn, drawing);
    }

    // The blur filter is itself an approximation of a Gaussian (in tests,
    // Skia's software blur), which the shader computes to 3 deviations: they
    // differ by up to 5 levels, along the edges of the glow, in about 2% of
    // the pixels.
    expect(
      results.values.every(
        (r) => r.largest <= 5 && r.overTwo <= 0.025 && r.lost == 0,
      ),
      isTrue,
      reason: '$results',
    );
  });

  testWidgets(
    'the single-pass shader draws the bars\' Gaussian blur within 1.5 '
    'levels of it worked out exactly',
    (tester) async {
      final glows = await _glows(tester);
      final largest = <String, double>{};

      for (final MapEntry(key: name, value: values) in cases.entries) {
        final glow = glows();
        addTearDown(glow.dispose);
        final bars = FFTBars()..values = values;
        addTearDown(bars.dispose);
        final key = Key(name);
        await tester.pumpWidget(
          _framed(key, CustomPaint(painter: FFTPainter(bars, _color, glow))),
        );
        final pixels = await _pixels(tester, key);
        final columns = (_width + 2 * _margin).toInt();
        var difference = 0.0;
        // Every third pixel across and down.
        for (var row = 0; row < _height + 2 * _margin; row += 3) {
          for (var column = 0; column < columns; column += 3) {
            final alpha = pixels[(row * columns + column) * 4 + 3];
            final exact = _exactAlpha(
              values,
              column + 0.5 - _margin,
              row + 0.5 - _margin,
            );
            difference = max(difference, (alpha - exact).abs());
          }
        }
        largest[name] = difference;
      }

      expect(
        largest.entries.every((r) => r.value <= 1.5),
        isTrue,
        reason: '$largest',
      );
    },
  );

  testWidgets('matches _exactAlpha under non-zero translation and high DPR '
      'scale transforms', (tester) async {
    final glows = await _glows(tester);
    final glow = glows();
    addTearDown(glow.dispose);
    final values = _playerSpectrum(5);

    const dx = 47.0;
    const dy = 123.0;
    const scale = 2.5;
    final imgW = (dx + _width * scale + 120).ceil();
    final imgH = (dy + _height * scale + 120).ceil();

    final pixels = (await tester.runAsync(() async {
      final recorder = ui.PictureRecorder();
      final canvas = Canvas(recorder);
      canvas.translate(dx, dy);
      canvas.scale(scale, scale);
      glow.paint(canvas, const Size(_width, _height), values, _color);
      final picture = recorder.endRecording();
      final image = await picture.toImage(imgW, imgH);
      picture.dispose();
      final data = await image.toByteData();
      image.dispose();
      return data!.buffer.asUint8List();
    }))!;

    var maxDiff = 0.0;
    for (var py = 0; py < imgH; py += 7) {
      for (var px = 0; px < imgW; px += 7) {
        final lx = (px + 0.5 - dx) / scale;
        final ly = (py + 0.5 - dy) / scale;
        final alpha = pixels[(py * imgW + px) * 4 + 3];
        final exact = _exactAlpha(values, lx, ly);
        maxDiff = max(maxDiff, (alpha - exact).abs());
      }
    }

    expect(maxDiff, lessThanOrEqualTo(1.5), reason: 'maxDiff=$maxDiff');
  });

  testWidgets('the halves above and below the middle line meet without a '
      'seam where the line crosses a row of pixels', (tester) async {
    final glows = await _glows(tester);
    final glow = glows();
    addTearDown(glow.dispose);
    final values = _playerSpectrum(3);
    final bars = FFTBars()..values = values;
    addTearDown(bars.dispose);
    const before = Key('before'), after = Key('after');

    // A box 161 high puts the middle line through the middle of a row.
    await tester.pumpWidget(_framed(before, _blurredBars(values), height: 161));
    final drawn = await _pixels(tester, before);
    await tester.pumpWidget(
      _framed(
        after,
        CustomPaint(painter: FFTPainter(bars, _color, glow)),
        height: 161,
      ),
    );
    final drawing = await _pixels(tester, after);

    // The bounds of the comparison above.
    final difference = _compare(drawn, drawing);
    expect(
      difference.largest <= 5 &&
          difference.overTwo <= 0.025 &&
          difference.lost == 0,
      isTrue,
      reason: '$difference',
    );
  });

  testWidgets('draws only the tight clipped local bounds and skips silent '
      'spectra', (tester) async {
    final glows = await _glows(tester);
    final glow = glows();
    addTearDown(glow.dispose);

    // 64 bars over 640 pixels are 10 wide, and the lone bar at index 20
    // (0.6 height) reaches 48 up and down from the middle at 80.
    // Horizontally tightened to the active bar plus 4 * sigma (48):
    // X: [195 - 48, 205 + 48] = [147, 253].
    // Vertically padded by 3 * sigma (36): Y: [-4, 164].
    final bars = FFTBars()..values = cases['a lone bar']!;
    addTearDown(bars.dispose);
    await tester.pumpWidget(
      _framed(
        const Key('lone'),
        CustomPaint(painter: FFTPainter(bars, _color, glow)),
      ),
    );
    expect(glow.lastActiveRect, const Rect.fromLTRB(147, -4, 253, 164));

    // All-zero spectrum produces zero draw calls (null active rect).
    final silent = FFTBars()..values = List<double>.filled(64, 0.0);
    addTearDown(silent.dispose);
    await tester.pumpWidget(
      _framed(
        const Key('silent'),
        CustomPaint(painter: FFTPainter(silent, _color, glow)),
      ),
    );
    expect(glow.lastActiveRect, isNull);
  });

  test('tanh matches reference formula across full domain', () {
    const samples = [
      -25.0,
      -20.0,
      -19.1,
      -5.0,
      -1.0,
      -0.25,
      -1e-6,
      0.0,
      1e-6,
      0.25,
      1.0,
      5.0,
      19.1,
      20.0,
      25.0,
    ];
    for (final x in samples) {
      final expected = x == 0.0
          ? 0.0
          : (x > 19.1 ? 1.0 : (x < -19.1 ? -1.0 : (exp(x) - exp(-x)) / (exp(x) + exp(-x))));
      expect(tanh(x), closeTo(expected, 1e-12), reason: 'tanh($x)');
    }
  });

  test('TraitHelpers.deserializeVectorF32 returns Float32List with exact values', () {
    final input = Float32List.fromList([0.0, 0.25, -1.5, 3.1415927, 42.0, 1e-4]);
    final serializer = BincodeSerializer();
    TraitHelpers.serializeVectorF32(input, serializer);
    final deserializer = BincodeDeserializer(serializer.bytes);
    final output = TraitHelpers.deserializeVectorF32(deserializer);

    expect(output, isA<List<double>>());
    expect(output.length, input.length);
    final outBytes = (output is Float32List
            ? output
            : Float32List.fromList(output))
        .buffer
        .asUint8List();
    final inBytes = input.buffer.asUint8List();
    expect(outBytes, orderedEquals(inBytes));
  });

  testWidgets('SpectrumGlow caches dirty float slots with bit-identical '
      'uniforms and re-uploads on new shader', (tester) async {
    final program = (await tester.runAsync(
      () => ui.FragmentProgram.fromAsset('lib/shaders/spectrum_glow.frag'),
    ))!;

    final uploaded = <int, double>{};
    var setFloatCalls = 0;
    final glow = SpectrumGlow(
      program.fragmentShader(),
      debugOnSetFloat: (index, value) {
        uploaded[index] = value;
        setFloatCalls += 1;
      },
    );
    addTearDown(glow.dispose);

    // Constructor zeroes all 512 bar slots + invSigma (513 calls).
    expect(setFloatCalls, SpectrumGlow.maxBars + 1);
    setFloatCalls = 0;

    final values = List<double>.filled(SpectrumGlow.maxBars, 0.0);
    values[0] = 0.5;
    values[10] = 0.75;
    values[20] = 0.25;

    void paintOnce() {
      final recorder = ui.PictureRecorder();
      final canvas = Canvas(recorder);
      glow.paint(canvas, const Size(_width, _height), values, _color);
      recorder.endRecording().dispose();
    }

    // First paint: only 3 non-zero bars + 4 color + 3 params + 2 bar window = 12.
    paintOnce();
    expect(setFloatCalls, 12);
    expect(uploaded[0], 0.5 * (_height / 2));
    expect(uploaded[10], 0.75 * (_height / 2));
    expect(uploaded[20], 0.25 * (_height / 2));
    expect(uploaded[SpectrumGlow.maxBars + 8], 0.0);
    expect(uploaded[SpectrumGlow.maxBars + 9], 20.0);
    final snapshot = Map<int, double>.of(uploaded);

    // Second identical paint: zero FFI setFloat calls.
    setFloatCalls = 0;
    paintOnce();
    expect(setFloatCalls, 0);
    expect(uploaded, equals(snapshot));

    // Third paint modifying 2 bars (expanding active max from 20 to 200):
    // 2 bar slots + 2 bar window slots = 4 FFI setFloat calls.
    values[10] = 0.9;
    values[200] = 0.4;
    setFloatCalls = 0;
    paintOnce();
    expect(setFloatCalls, 4);
    expect(uploaded[10], 0.9 * (_height / 2));
    expect(uploaded[200], 0.4 * (_height / 2));
    expect(uploaded[SpectrumGlow.maxBars + 8], 0.0);
    expect(uploaded[SpectrumGlow.maxBars + 9], 200.0);

    // A freshly created SpectrumGlow re-uploads every slot.
    var freshCalls = 0;
    final freshGlow = SpectrumGlow(
      program.fragmentShader(),
      debugOnSetFloat: (_, _) => freshCalls += 1,
    );
    addTearDown(freshGlow.dispose);
    expect(freshCalls, SpectrumGlow.maxBars + 1);
    freshCalls = 0;
    final recorder = ui.PictureRecorder();
    freshGlow.paint(Canvas(recorder), const Size(_width, _height), values, _color);
    recorder.endRecording().dispose();
    expect(freshCalls, 13);
  });
}
