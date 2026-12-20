import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/widgets/visualizer/lab/lab_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_plan_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_rows_painter.dart';

void main() {
  test('plan enum choices draw the matching section, cut, and moment', () {
    const plan = VisualizerPlan(
      length: 20,
      sections: [
        VisualizerPlanSection(
          start: 0,
          end: 20,
          label: 'A',
          tier: VisualizerSectionTier.high,
        ),
      ],
      cuts: [
        VisualizerPlanCut(
          time: 4,
          shot: 'named-by-scene',
          size: VisualizerShotSize.top,
          fill: 0,
          strong: false,
          dress: 'scene-transition',
          first: false,
        ),
      ],
      looks: [],
      moments: [
        VisualizerPlanMoment(
          time: 8,
          strength: VisualizerMomentStrength.strong,
          effect: 'scene-effect',
        ),
      ],
    );

    final section = labSectionsOf(plan).single;
    final marks = labPlanMarksOf(plan);
    expect(section.tier, LabTier.high);
    expect(labTierColor(section.tier), isNot(labTierColor(LabTier.quiet)));
    expect(marks.first.size, VisualizerShotSize.top);
    expect(marks.first.shotName, 'named-by-scene');
    expect(marks.first.dress, 'scene-transition');
    expect(marks.last.strong, isTrue);
    expect(marks.last.effect, 'scene-effect');
  });

  test('facts of a plan section reach the lab section', () {
    const plan = VisualizerPlan(
      length: 20,
      sections: [
        VisualizerPlanSection(
          start: 0,
          end: 10,
          label: 'A',
          tier: VisualizerSectionTier.quiet,
        ),
        VisualizerPlanSection(
          start: 10,
          end: 20,
          label: 'B',
          tier: VisualizerSectionTier.high,
          facts: VisualizerSectionFacts(
            bpm: 138,
            bpmStart: 136,
            bpmEnd: 141,
            meter: '7/8',
            meterChanges: false,
            loudnessLu: 6.2,
            energy: 0.71,
            drums: 0.84,
            feelHz: 3.1,
            visualPaceDivisor: 2,
            lift: true,
            tempoShift: true,
            meterShift: true,
            roll: VisualizerKickRoll(
              start: 11,
              end: 14,
              k: 4,
              bpm: 552,
              measuredBpm: 549.5,
              strength: 0.8,
            ),
          ),
        ),
      ],
      cuts: [],
      looks: [],
      moments: [],
    );
    final sections = labSectionsOf(plan);
    expect(sections[0].hasFacts, isFalse);
    expect(sections[0].bpm, isNull);
    final b = sections[1];
    expect(b.hasFacts, isTrue);
    expect((b.bpm, b.bpmStart, b.bpmEnd, b.meter), (138, 136, 141, '7/8'));
    expect((b.loudnessLu, b.energy, b.drums), (6.2, 0.71, 0.84));
    expect((b.lift, b.tempoShift, b.meterShift), (true, true, true));
    expect((b.rollK, b.rollMeasuredBpm), (4, 549.5));
    expect((b.feelHz, b.visualPaceDivisor), (3.1, 2));
    expect((sections[0].rollK, sections[0].rollMeasuredBpm), (null, null));
  });

  test('a hub profile that sends no pace divisor reads as 1', () {
    const plan = VisualizerPlan(
      length: 10,
      sections: [
        VisualizerPlanSection(
          start: 0,
          end: 10,
          label: 'A',
          tier: VisualizerSectionTier.quiet,
          facts: VisualizerSectionFacts(
            meterChanges: false,
            energy: 0.5,
            drums: 0.5,
            lift: false,
            tempoShift: false,
            meterShift: false,
            visualPaceDivisor: 0,
          ),
        ),
      ],
      cuts: [],
      looks: [],
      moments: [],
    );
    final a = labSectionsOf(plan).single;
    expect(a.visualPaceDivisor, 1);
    expect(a.feelHz, isNull);
  });
}
