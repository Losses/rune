import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/widgets/visualizer/lab/lab_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_tooltip.dart';
import 'package:rune/widgets/visualizer/lab/lab_timeline_math.dart';

LabSection _section({
  bool hasFacts = true,
  double? bpm = 138,
  String? meter = '7/8',
  bool meterChanges = false,
  double? loudnessLu = 6.2,
  double? energy = 0.71,
  double? drums = 0.84,
  double? bpmStart,
  double? bpmEnd,
  bool lift = false,
  bool tempoShift = false,
  bool meterShift = false,
  int? rollK,
  double? feelHz,
  int visualPaceDivisor = 1,
}) => LabSection(
  start: 61,
  end: 95.5,
  label: 'B',
  tier: VisualizerSectionTier.high,
  hasFacts: hasFacts,
  bpm: bpm,
  bpmStart: bpm == null ? null : (bpmStart ?? 136),
  bpmEnd: bpm == null ? null : (bpmEnd ?? 141),
  meter: meter,
  meterChanges: meterChanges,
  loudnessLu: loudnessLu,
  energy: energy,
  drums: drums,
  lift: lift,
  tempoShift: tempoShift,
  meterShift: meterShift,
  rollK: rollK,
  feelHz: feelHz,
  visualPaceDivisor: visualPaceDivisor,
  rollMeasuredBpm: rollK == null ? null : 660.6,
);

String? _text(List<LabTipLine> lines, String key) =>
    lines.where((l) => l.key == key).map((l) => l.text).firstOrNull;

void main() {
  test('a roll adds a Roll line; none without', () {
    expect(
      _text(labSectionTipLines(_section(rollK: 4)), 'Roll'),
      '×4 · 661/min',
    );
    expect(_text(labSectionTipLines(_section()), 'Roll'), isNull);
  });

  test('the first line stays label, tier and times', () {
    final plain = labSectionTipLines(_section(hasFacts: false));
    expect(plain, hasLength(1));
    expect(plain.single.text, 'B  high  1:01.0–1:35.5');
    expect(
      labSectionTipLines(_section()).first.text,
      plain.single.text,
      reason: 'facts add lines after it',
    );
  });

  test('facts add tempo, meter, level and drums lines; lift only when it '
      'lifts', () {
    final lines = labSectionTipLines(_section());
    expect(_text(lines, 'Tempo'), '~138 BPM (est.)  (136 → 141)');
    expect(_text(lines, 'Meter'), '7/8');
    expect(_text(lines, 'Level'), '+6.2 LU  energy 0.71');
    expect(_text(lines, 'Drums'), '0.84');
    expect(_text(lines, 'Lift'), isNull);
    expect(lines.where((l) => l.dim), isEmpty);

    final more = labSectionTipLines(
      _section(
        lift: true,
        tempoShift: true,
        meterShift: true,
        meterChanges: true,
        loudnessLu: null,
      ),
    );
    expect(_text(more, 'Lift'), 'lifts over the section before');
    expect(_text(more, 'Meter'), '7/8, changes');
    expect(_text(more, 'Level'), 'energy 0.71');
    expect(more.where((l) => l.dim).map((l) => l.text), [
      "off the song's tempo",
      "off the song's meter",
    ]);

    final free = labSectionTipLines(_section(bpm: null, meter: null));
    expect(_text(free, 'Tempo'), 'free');
    expect(_text(free, 'Meter'), 'free');
  });

  test('the tempo is an estimate, and a visual pace divisor is told', () {
    final two = labSectionTipLines(
      _section(bpm: 168, bpmStart: 168, bpmEnd: 168, visualPaceDivisor: 2),
    );
    expect(_text(two, 'Tempo'), '~168 BPM (est.) · 1/2× visual');
    final drifting = labSectionTipLines(
      _section(bpm: 168, bpmStart: 160, bpmEnd: 170, visualPaceDivisor: 2),
    );
    expect(
      _text(drifting, 'Tempo'),
      '~168 BPM (est.)  (160 → 170) · 1/2× visual',
    );
    for (final d in [0, 1]) {
      final one = labSectionTipLines(_section(visualPaceDivisor: d));
      expect(_text(one, 'Tempo'), '~138 BPM (est.)  (136 → 141)');
    }
  });

  test('a finite feel adds a Feel row; none when null or not finite', () {
    expect(_text(labSectionTipLines(_section(feelHz: 3.1)), 'Feel'), '3.1 Hz');
    expect(_text(labSectionTipLines(_section()), 'Feel'), isNull);
    expect(
      _text(labSectionTipLines(_section(feelHz: double.nan)), 'Feel'),
      isNull,
    );
  });

  test('negative zero level prints as zero, without a plus and a minus', () {
    for (final lu in [-0.0, -0.04]) {
      final text = _text(labSectionTipLines(_section(loudnessLu: lu)), 'Level');
      expect(text, startsWith('0.0 LU'));
      expect(text, isNot(contains('+-')));
      expect(text, isNot(contains('-')));
    }
    expect(
      _text(labSectionTipLines(_section(loudnessLu: 0.0)), 'Level'),
      startsWith('+0.0 LU'),
    );
    expect(
      _text(labSectionTipLines(_section(loudnessLu: -3.25)), 'Level'),
      startsWith('-3.'),
    );
  });

  test('a tempo that rounds to no drift is shown as the value alone', () {
    final same = labSectionTipLines(
      _section(bpm: 120, bpmStart: 119.8, bpmEnd: 120.2),
    );
    expect(_text(same, 'Tempo'), '~120 BPM (est.)');
    final drift = labSectionTipLines(
      _section(bpm: 120, bpmStart: 118, bpmEnd: 122),
    );
    expect(_text(drift, 'Tempo'), '~120 BPM (est.)  (118 → 122)');
  });

  test('values that are not finite show a dash and never throw', () {
    for (final v in [double.nan, double.infinity, double.negativeInfinity]) {
      final lines = labSectionTipLines(
        _section(
          bpm: v,
          bpmStart: v,
          bpmEnd: v,
          loudnessLu: v,
          energy: v,
          drums: v,
        ),
      );
      expect(_text(lines, 'Tempo'), '— BPM');
      expect(_text(lines, 'Level'), '— LU  energy —');
      expect(_text(lines, 'Drums'), '—');
    }
    expect(labFormatTime(double.nan), '—');
    expect(labFormatTime(double.infinity, tenths: true), '—');
  });

  testWidgets('the label does not overflow in a narrow overlay or at 2x text', (
    tester,
  ) async {
    const tip = LabTip('1:01.0', [
      LabTipLine('B  high  1:01.0–1:35.5'),
      LabTipLine(
        '~138 BPM (est.)  (136 → 141) and a very long tail of words',
        key: 'Tempo',
      ),
      LabTipLine('+6.2 LU  energy 0.71', key: 'Level'),
    ]);
    for (final scale in [1.0, 2.0]) {
      for (final width in [320.0, 200.0]) {
        await tester.pumpWidget(
          FluentApp(
            builder: (context, child) => MediaQuery(
              data: MediaQuery.of(
                context,
              ).copyWith(textScaler: TextScaler.linear(scale)),
              child: child!,
            ),
            home: Center(
              child: SizedBox(
                width: width,
                height: 600,
                child: const Stack(
                  children: [LabTipLabel(tip: tip, anchor: Offset(20, 20))],
                ),
              ),
            ),
          ),
        );
        expect(tester.takeException(), isNull, reason: '$width @ $scale');
      }
    }
  });
}
