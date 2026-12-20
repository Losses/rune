import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show ValueListenable;

import '../../../bindings/bindings.dart';
import '../../../providers/visualizer_lab.dart';
import 'lab_cards.dart';
import 'lab_plan_data.dart';
import 'lab_section_flow.dart';
import 'lab_segmented.dart';
import 'lab_timeline_math.dart';

/// The pages of the Play card.
enum LabCardPage { play, song }

// The switch between the pages, in the card's header: a fixed width, since the
// header's row has none to give it.
const _switchWidth = 120.0;

// Digits of one width, so that numbers line up as they change.
const _tabular = TextStyle(fontFeatures: [FontFeature.tabularFigures()]);

// The most chips each group of the Tone section shows.
const _moodChips = 4;
const _moodChipsWhenNoneIsOn = 2;
const _soundChips = 5;
const _genreChips = 2;

// The tone axes in the order the page shows them.
const _toneAxes = [
  'energy',
  'valence',
  'arousal',
  'danceability',
  'acousticness',
  'instrumentalness',
];

/// The Play card's body with its two pages, Play and Song. The header (the
/// scene's name, and the switch between the pages) stays where it is as the
/// pages change, so the card does not change height with the page. The pages
/// replace each other, rather than stack, so the card is as tall as the one on
/// show needs.
class LabPlayCardBody extends StatelessWidget {
  const LabPlayCardBody({
    super.key,
    required this.lab,
    required this.page,
    required this.picker,
    this.analysisExtras = const [],
  });

  final VisualizerLabProvider lab;

  /// The page on show; the card's owner keeps it, so that the page does not
  /// change with the layout.
  final ValueNotifier<LabCardPage> page;

  /// The scene's name, as a title that picks another scene.
  final Widget picker;

  /// More lines for the Analysis section of the Song page.
  final List<Widget> analysisExtras;

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<LabCardPage>(
      valueListenable: page,
      builder: (context, current, _) {
        final header = Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Expanded(
              child: Align(
                alignment: Alignment.centerLeft,
                child: current == LabCardPage.play
                    ? picker
                    : Padding(
                        padding: const EdgeInsets.all(labTitleInset),
                        child: Text(
                          'Song',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: FluentTheme.of(context).typography.subtitle,
                        ),
                      ),
              ),
            ),
            const SizedBox(width: 8),
            SizedBox(
              width: _switchWidth,
              child: LabSegmented<LabCardPage>(
                value: current,
                items: const [
                  (LabCardPage.play, 'Play'),
                  (LabCardPage.song, 'Song'),
                ],
                onChanged: (value) => page.value = value,
              ),
            ),
          ],
        );
        return switch (current) {
          LabCardPage.play => LabPlayBody(lab: lab, header: header),
          LabCardPage.song => LabSongBody(
            lab: lab,
            header: header,
            analysisExtras: analysisExtras,
          ),
        };
      },
    );
  }
}

/// The body of the Song page: what the chart and the song's Semantic Tone say
/// of the song, in sections that flow into columns as the Play page's do. It
/// listens to [VisualizerLabProvider.song], which changes with a song or a plan,
/// never with a frame, and to whether the plan is paused by a forced level (see
/// [_PausedBuilder]), which changes with a click, not with a frame either.
class LabSongBody extends StatelessWidget {
  const LabSongBody({
    super.key,
    required this.lab,
    this.header,
    this.analysisExtras = const [],
  });

  final VisualizerLabProvider lab;
  final Widget? header;

  /// More lines for the Analysis section.
  final List<Widget> analysisExtras;

  @override
  Widget build(BuildContext context) {
    final lines = LayoutBuilder(
      builder: (context, constraints) => SingleChildScrollView(
        primary: false,
        child: ValueListenableBuilder<LabSongInfo?>(
          valueListenable: lab.song,
          builder: (context, info, _) => _PausedBuilder(
            now: lab.now,
            // A click on the Play page forces a level, and the song does not
            // change with it: the page that says "not ready" must follow.
            builder: (context, paused) => _SongSections(
              info: info,
              paused: paused,
              flowHeight: constraints.maxHeight,
              analysisExtras: analysisExtras,
            ),
          ),
        ),
      ),
    );
    final header = this.header;
    if (header == null) return lines;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        header,
        const SizedBox(height: 8),
        Flexible(
          child: Padding(
            padding: const EdgeInsets.only(left: labTitleInset),
            child: lines,
          ),
        ),
      ],
    );
  }
}

/// Builds with whether a level is forced (the plan is paused), from the frame
/// readout `now`: it listens to it but rebuilds only when that answer changes,
/// not with each frame's readout.
class _PausedBuilder extends StatefulWidget {
  const _PausedBuilder({required this.now, required this.builder});

  final ValueListenable<VisualizerLabNow?> now;
  final Widget Function(BuildContext context, bool paused) builder;

  @override
  State<_PausedBuilder> createState() => _PausedBuilderState();
}

class _PausedBuilderState extends State<_PausedBuilder> {
  late bool _paused = widget.now.value?.forcedLevel != null;

  @override
  void initState() {
    super.initState();
    widget.now.addListener(_changed);
  }

  @override
  void didUpdateWidget(_PausedBuilder old) {
    super.didUpdateWidget(old);
    if (old.now != widget.now) {
      old.now.removeListener(_changed);
      widget.now.addListener(_changed);
      _paused = widget.now.value?.forcedLevel != null;
    }
  }

  @override
  void dispose() {
    widget.now.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    final paused = widget.now.value?.forcedLevel != null;
    if (paused != _paused) setState(() => _paused = paused);
  }

  @override
  Widget build(BuildContext context) => widget.builder(context, _paused);
}

class _SongSections extends StatelessWidget {
  const _SongSections({
    required this.info,
    required this.paused,
    required this.flowHeight,
    required this.analysisExtras,
  });

  final LabSongInfo? info;
  final bool paused;
  final double flowHeight;
  final List<Widget> analysisExtras;

  @override
  Widget build(BuildContext context) {
    final info = this.info;
    if (info == null) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            'No analysis for this song yet.',
            style: FluentTheme.of(context).typography.caption,
          ),
          const SizedBox(height: 4),
          _Secondary(
            'A chart is made while the song plays; Semantic Tone comes from a '
            'library scan.',
          ),
        ],
      );
    }
    final profile = info.profile;
    final song = info.song;
    final tone = song?.tone;
    return LabSectionFlow(
      columnWidth: labLineWidth,
      fitContent: true,
      minColumnWidth: labLineMinWidth,
      flowHeight: flowHeight,
      sectionGap: 8,
      children: [
        if (profile == null)
          labLine(
            context,
            'Chart',
            _Secondary(
              paused ? 'Plan paused while the level is forced' : 'Not ready',
            ),
          )
        else
          ..._rhythmLines(context, profile),
        if (tone == null)
          labLine(context, 'Tone', const _Secondary('No Semantic Tone V2'))
        else
          ..._toneLines(context, tone),
        labLine(context, 'Prior', _priorLine(context, song)),
        ...analysisExtras,
      ],
    );
  }

  List<Widget> _rhythmLines(BuildContext context, VisualizerSongProfile p) {
    final bpm = p.bpm;
    final confidence = p.tempoConfidence;
    final meter = p.meter;
    final feel = p.feelHz;
    final dynamics = p.dynamics;
    final lra = p.lraLu;
    final percussive = p.percussive;
    final roll = _rollText(p);
    return [
      labLine(
        context,
        'Tempo',
        _Fields(context, [
          (
            '${bpm == null ? labDash : labBpmEstimate(bpm)}'
                '${meter == null ? '' : '  $meter'}',
            true,
          ),
          // The BPM is the analysis' own; the scenes count this song's beat at
          // a fraction of it.
          if (p.visualPaceDivisor > 1)
            ('1/${p.visualPaceDivisor}\u00d7 visual', true),
          (
            switch (p.tempoState) {
              VisualizerTempoState.free => 'Free',
              VisualizerTempoState.steady => 'Steady',
              VisualizerTempoState.shifting => 'Shifting',
            },
            true,
          ),
          if (p.meterVariable) ('Variable', true),
          if (confidence != null) ('conf ${labFmt(confidence, 2)}', false),
        ]).build(),
      ),
      if (roll != null) labLine(context, 'Roll', _Num(roll)),
      labLine(
        context,
        'Feel',
        _Num(feel == null ? labDash : '${labFmt(feel, 1)} Hz'),
      ),
      labLine(
        context,
        'Dynamics',
        dynamics == null
            ? const Text('Unknown')
            : _Num(
                lra != null && lra.isFinite
                    ? 'LRA ${labFmt(lra, 1)} LU'
                    : _pct(dynamics),
              ),
      ),
      labLine(
        context,
        'Drums',
        p.drumless ? const Text('Drumless') : _Num(_pct(p.drumWeight)),
      ),
      labLine(
        context,
        'Mix',
        percussive == null
            ? const Text(labDash)
            : _Num('H ${_pct(1 - percussive)}  P ${_pct(percussive)}'),
      ),
    ];
  }

  List<Widget> _toneLines(BuildContext context, VisualizerSongTone tone) {
    final channels = [
      for (final c in tone.channels)
        if (c.mood && c.score.isFinite) c,
    ]..sort(_byScore);
    final active = channels.where((c) => c.score >= c.threshold).isNotEmpty;
    final moods = channels.take(active ? _moodChips : _moodChipsWhenNoneIsOn);
    final sound = _tagsOf(tone, 'instrument:', _soundChips);
    final genre = _tagsOf(tone, 'genre:', _genreChips);
    final axes = [
      for (final name in _toneAxes)
        for (final t in tone.tones)
          if (t.name == name) t,
    ];
    final theme = FluentTheme.of(context);
    return [
      if (moods.isNotEmpty)
        labLine(
          context,
          'Mood',
          _Fields(context, [
            for (final c in moods)
              ('${c.name} ${labFmt(c.score, 2)}', c.score >= c.threshold),
          ]).build(),
        ),
      if (axes.isNotEmpty)
        labLine(
          context,
          'Tone',
          Text.rich(
            TextSpan(
              style: _tabular,
              children: [
                for (var i = 0; i < axes.length; i++) ...[
                  if (i > 0) const TextSpan(text: '  '),
                  TextSpan(
                    text: '${_capital(axes[i].name)} ',
                    style: TextStyle(
                      color: theme.resources.textFillColorSecondary,
                    ),
                  ),
                  TextSpan(text: _pct(axes[i].value)),
                ],
              ],
            ),
          ),
        ),
      if (sound.isNotEmpty)
        labLine(
          context,
          'Sound',
          _Fields(context, [
            for (final t in sound) (_percent(t), t.value >= 0.5),
          ]).build(),
        ),
      if (genre.isNotEmpty)
        labLine(
          context,
          'Genre',
          _Fields(context, [
            for (final t in genre) (_percent(t), t.value >= 0.5),
          ]).build(),
        ),
    ];
  }

  Widget _priorLine(BuildContext context, VisualizerSongInfo? song) {
    final prior = song?.prior;
    final tone = song?.tone;
    final given = prior is VisualizerPriorStateGiven;
    if (!given && tone == null) return const Text('DSP only');
    return _Fields(context, [
      ('Semantic Tone V2', true),
      if (prior is VisualizerPriorStateGiven && prior.used)
        ('drumless prior', true),
      if (!given) ('no prior', false),
      if (tone?.calibratedModel == false) ('uncalibrated', false),
    ]).build();
  }
}

double _scoreKey(double v) => v.isFinite ? v : double.negativeInfinity;

int _byScore(VisualizerToneChannel a, VisualizerToneChannel b) {
  final byScore = _scoreKey(b.score).compareTo(_scoreKey(a.score));
  return byScore != 0 ? byScore : a.slug.compareTo(b.slug);
}

// The likeliest [count] tags that start with [prefix], by name without it.
List<VisualizerToneValue> _tagsOf(
  VisualizerSongTone tone,
  String prefix,
  int count,
) {
  final tags =
      [
        for (final t in tone.tags)
          if (t.name.startsWith(prefix) &&
              t.name.length > prefix.length &&
              t.value.isFinite)
            VisualizerToneValue(
              name: _capital(t.name.substring(prefix.length)),
              value: t.value,
            ),
      ]..sort((a, b) {
        final byValue = _scoreKey(b.value).compareTo(_scoreKey(a.value));
        return byValue != 0 ? byValue : a.name.compareTo(b.name);
      });
  return tags.take(count).toList();
}

String _capital(String s) =>
    s.isEmpty ? s : s[0].toUpperCase() + s.substring(1);

// [v] as a whole percent, or a dash when it is not finite (never "—%").
String _pct(double v) => v.isFinite ? '${labFmtRound(v * 100)}%' : labDash;

String _percent(VisualizerToneValue t) => '${t.name} ${_pct(t.value)}';

class _Secondary extends StatelessWidget {
  const _Secondary(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    return Text(
      text,
      style: theme.typography.caption?.copyWith(
        color: theme.resources.textFillColorSecondary,
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
  }
}

/// A number or a line of them, in digits of one width.
class _Num extends StatelessWidget {
  const _Num(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Text(text, style: _tabular);
}

// A roll's rate: the measured one, or the chart's when that is no rate.
double _rateOf(VisualizerKickRoll r) =>
    r.measuredBpm.isFinite && r.measuredBpm > 0 ? r.measuredBpm : r.bpm;

/// "×4  661/min  2 spans": the k with the longest total duration (the first
/// of a tie), the longest span's measured rate and the number of spans; null
/// when no roll has a start before its end.
String? _rollText(VisualizerSongProfile p) {
  final rolls = [
    for (final r in p.kickRolls)
      if (r.start.isFinite && r.end.isFinite && r.end > r.start) r,
  ];
  if (rolls.isEmpty) return null;
  final total = <int, double>{};
  for (final r in rolls) {
    total[r.k] = (total[r.k] ?? 0) + (r.end - r.start);
  }
  final k = total.entries.reduce((a, b) => b.value > a.value ? b : a).key;
  final spans = rolls.where((r) => r.k == k).toList();
  final longest = spans.reduce(
    (a, b) => b.end - b.start > a.end - a.start ? b : a,
  );
  return '\u00d7$k  ${labFmtRound(_rateOf(longest))}/min  '
      '${spans.length} ${spans.length == 1 ? 'span' : 'spans'}';
}

/// Fields in one line of text, joined by two spaces: the main ones in the text
/// color, the others in the secondary one.
class _Fields {
  const _Fields(this.context, this.fields);

  final BuildContext context;
  final List<(String, bool)> fields;

  Widget build() {
    final secondary = FluentTheme.of(context).resources.textFillColorSecondary;
    return Text.rich(
      TextSpan(
        style: _tabular,
        children: [
          for (var i = 0; i < fields.length; i++) ...[
            if (i > 0) const TextSpan(text: '  '),
            TextSpan(
              text: fields[i].$1,
              style: fields[i].$2 ? null : TextStyle(color: secondary),
            ),
          ],
        ],
      ),
    );
  }
}
