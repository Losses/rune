import 'dart:math' as math;

import '../../../bindings/bindings.dart';

import 'lab_data.dart';

/// What the Song page shows of the song on hand: what the chart says of it
/// (from the plan) and its Semantic Tone and prior (from the song's own record,
/// which a song with no chart yet has too).
class LabSongInfo {
  const LabSongInfo({this.profile, this.song});

  /// None while the song has no plan.
  final VisualizerSongProfile? profile;

  /// None for a song that is not the local player's, such as a stream's.
  final VisualizerSongInfo? song;

  /// What [response] says of the song, or null when it says nothing.
  static LabSongInfo? of(VisualizerPlanResponse response) {
    final profile = response.plan?.profile;
    final song = response.song;
    if (profile == null && song == null) return null;
    return LabSongInfo(profile: profile, song: song);
  }

  @override
  bool operator ==(Object other) =>
      other is LabSongInfo && other.profile == profile && other.song == song;

  @override
  int get hashCode => Object.hash(profile, song);
}

/// The sections of a plan.
List<LabSection> labSectionsOf(VisualizerPlan plan) =>
    List.unmodifiable([for (final s in plan.sections) _sectionOf(s)]);

LabSection _sectionOf(VisualizerPlanSection s) {
  final f = s.facts;
  if (f == null) {
    return LabSection(start: s.start, end: s.end, label: s.label, tier: s.tier);
  }
  return LabSection(
    start: s.start,
    end: s.end,
    label: s.label,
    tier: s.tier,
    hasFacts: true,
    bpm: f.bpm,
    bpmStart: f.bpmStart,
    bpmEnd: f.bpmEnd,
    meter: f.meter,
    loudnessLu: f.loudnessLu,
    energy: f.energy,
    drums: f.drums,
    lift: f.lift,
    tempoShift: f.tempoShift,
    meterShift: f.meterShift,
    meterChanges: f.meterChanges,
    rollK: f.roll?.k,
    rollMeasuredBpm: f.roll?.measuredBpm,
    feelHz: f.feelHz,
    visualPaceDivisor: math.max(1, f.visualPaceDivisor),
  );
}

/// The kick rolls of a plan, in the order of the chart: the spans that start
/// before they end.
List<LabKickRollSpan> labKickRollsOf(VisualizerPlan plan) => List.unmodifiable([
  for (final r in plan.profile?.kickRolls ?? const <VisualizerKickRoll>[])
    if (r.start.isFinite && r.end.isFinite && r.end > r.start)
      LabKickRollSpan(
        start: r.start,
        end: r.end,
        k: r.k,
        measuredBpm: r.measuredBpm.isFinite && r.measuredBpm > 0
            ? r.measuredBpm
            : r.bpm,
      ),
]);

/// The cuts, looks and moments of a plan as marks, sorted by time.
List<LabMark> labPlanMarksOf(VisualizerPlan plan) {
  final marks = <LabMark>[
    for (final c in plan.cuts)
      LabMark.cut(
        time: c.time,
        shotName: c.shot,
        size: c.size,
        fill: c.fill,
        strong: c.strong,
        dress: c.dress,
        first: c.first,
      ),
    for (final l in plan.looks) LabMark.look(time: l.time, lookName: l.look),
    for (final m in plan.moments)
      LabMark.moment(
        time: m.time,
        strong: m.strength == VisualizerMomentStrength.strong,
        effect: m.effect,
      ),
  ];
  // The sort is stable in effect: equal times keep the order of the kinds.
  final indexed = [for (var i = 0; i < marks.length; i++) (i, marks[i])]
    ..sort((a, b) {
      final t = a.$2.time.compareTo(b.$2.time);
      return t != 0 ? t : a.$1.compareTo(b.$1);
    });
  return List.unmodifiable([for (final e in indexed) e.$2]);
}

/// Two sorted lists of marks as one, sorted by time.
List<LabMark> labMergeMarks(List<LabMark> a, List<LabMark> b) {
  if (b.isEmpty) return List.of(a);
  if (a.isEmpty) return List.of(b);
  final out = <LabMark>[];
  var i = 0;
  var j = 0;
  while (i < a.length && j < b.length) {
    out.add(a[i].time <= b[j].time ? a[i++] : b[j++]);
  }
  while (i < a.length) {
    out.add(a[i++]);
  }
  while (j < b.length) {
    out.add(b[j++]);
  }
  return out;
}
