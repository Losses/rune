import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/providers/visualizer_lab.dart';
import 'package:rune/providers/visualizer_scenes.dart';
import 'package:rune/widgets/visualizer/lab/lab_cards.dart';
import 'package:rune/widgets/visualizer/lab/lab_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_overlay.dart';
import 'package:rune/widgets/visualizer/lab/lab_pip_layout.dart';
import 'package:rune/widgets/visualizer/lab/lab_plan_data.dart';
import 'package:rune/widgets/visualizer/lab/lab_segmented.dart';
import 'package:rune/widgets/visualizer/lab/lab_song_card.dart';
import 'package:rune/widgets/visualizer/lab/lab_splitter.dart';
import 'package:rune/widgets/visualizer/lab/lab_views.dart';
import 'package:rune/widgets/visualizer/visualizer_controller.dart';

class _FakeLab extends ChangeNotifier implements VisualizerLabProvider {
  @override
  final now = ValueNotifier<VisualizerLabNow?>(null);

  @override
  final song = ValueNotifier<LabSongInfo?>(null);

  @override
  final timeline = ValueNotifier<LabTimelineData>(LabTimelineData(length: 180));

  @override
  final rowsModel = LabRowsModel();

  @override
  bool get peeking => false;

  @override
  double? cardsHeight;

  @override
  double? sceneWidth;

  @override
  LabPipLayout pipLayout = const LabPipLayout();

  @override
  void setPipLayout(LabPipLayout layout, {bool save = true}) {
    pipLayout = layout;
    notifyListeners();
  }

  @override
  double? get labelWidth => null;

  @override
  void setSceneWidth(double? width, {bool save = true}) {
    sceneWidth = width;
    notifyListeners();
  }

  @override
  void setBodyShown(bool value) {}

  @override
  void setPeeking(bool peeking) {}

  @override
  void play(VisualizerLabCommand command, {String? markLabel}) {}

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _FakeScenes extends ChangeNotifier implements VisualizerScenesProvider {
  @override
  List<VisualizerScene> get scenes => const [];

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

VisualizerSongProfile _profile({
  double? bpm = 128,
  VisualizerTempoState state = VisualizerTempoState.steady,
  bool variable = false,
  bool drumless = false,
  int visualPaceDivisor = 1,
  List<VisualizerKickRoll> rolls = const [],
}) => VisualizerSongProfile(
  bpm: bpm,
  tempoState: state,
  tempoConfidence: 0.82,
  meter: '4/4',
  meterVariable: variable,
  feelHz: 5.3,
  dynamics: 0.56,
  lraLu: 7.2,
  drumWeight: drumless ? 0.1 : 0.92,
  drumless: drumless,
  visualPaceDivisor: visualPaceDivisor,
  percussive: 0.38,
  kickRolls: rolls,
);

VisualizerKickRoll _roll({
  double start = 0,
  double end = 4,
  int k = 4,
  double bpm = 667,
}) => VisualizerKickRoll(
  start: start,
  end: end,
  k: k,
  bpm: bpm,
  measuredBpm: bpm - 6,
  strength: 0.9,
);

VisualizerToneChannel _channel(
  String name,
  double score, {
  double threshold = 0.5,
  bool mood = true,
}) => VisualizerToneChannel(
  slug: name.toLowerCase(),
  name: name,
  mood: mood,
  score: score,
  threshold: threshold,
);

VisualizerSongInfo _song({
  List<VisualizerToneChannel>? channels,
  List<VisualizerToneValue>? tags,
  bool tone = true,
}) => VisualizerSongInfo(
  tone: tone
      ? VisualizerSongTone(
          tones: [
            for (final n in [
              'valence',
              'arousal',
              'energy',
              'danceability',
              'acousticness',
              'instrumentalness',
            ])
              VisualizerToneValue(name: n, value: 0.5),
          ],
          channels:
              channels ??
              [
                _channel('Relax', 0.71),
                _channel('Mellow', 0.6),
                _channel('Lounge', 0.55),
                _channel('Upbeat', 0.54),
                _channel('Emotional', 0.53),
                _channel('Night', 0.9, mood: false),
              ],
          tags: tags ?? const [],
          calibratedModel: true,
        )
      : null,
  prior: const VisualizerPriorStateGiven(
    acousticSolo: 0.82,
    confidence: 0.9,
    used: true,
  ),
);

const _desktop = Size(1600, 900);

void main() {
  late _FakeLab lab;

  Future<void> pump(
    WidgetTester tester,
    Size size, {
    double textScale = 1,
  }) async {
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    lab = _FakeLab();
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<VisualizerLabProvider>.value(value: lab),
          ChangeNotifierProvider<VisualizerScenesProvider>.value(
            value: _FakeScenes(),
          ),
          ChangeNotifierProvider(
            create: (_) => ScreenSizeProvider.withWriter(null, (_) async {}),
          ),
        ],
        child: FluentApp(
          builder: (context, child) => MediaQuery(
            data: MediaQuery.of(
              context,
            ).copyWith(textScaler: TextScaler.linear(textScale)),
            child: child!,
          ),
          home: LabBody(controller: VisualizerController()),
        ),
      ),
    );
    await tester.pump();
  }

  Finder card(String label) =>
      find.byWidgetPredicate((w) => w is LabCard && w.label == label);

  Future<void> openSong(WidgetTester tester) async {
    tester
        .widget<LabSegmented<LabCardPage>>(
          find.byType(LabSegmented<LabCardPage>),
        )
        .onChanged(LabCardPage.song);
    await tester.pump();
  }

  // A field of a line of rich text: found as part of the text of one widget.
  Finder field(String text) => find.textContaining(text, findRichText: true);

  Future<void> show(WidgetTester tester, LabSongInfo? info) async {
    lab.song.value = info;
    await tester.pump();
  }

  testWidgets('the Play card opens on Play; Song swaps the body and keeps the '
      'header height', (tester) async {
    await pump(tester, _desktop);
    expect(find.byType(LabPlayBody), findsOneWidget);
    expect(find.byType(LabSongBody), findsNothing);
    final switcher = tester.getRect(find.byType(LabSegmented<LabCardPage>));
    expect(switcher.width, 120);
    expect(switcher.height, 30);
    final picker = tester.getRect(find.byType(LabScenePicker));

    await tester.tap(find.text('Song'));
    await tester.pump(const Duration(milliseconds: 150));
    expect(find.byType(LabPlayBody), findsNothing);
    expect(find.byType(LabSongBody), findsOneWidget);
    expect(
      tester.getRect(find.byType(LabSegmented<LabCardPage>)),
      switcher,
      reason: 'the switch does not move with the page',
    );
    // The Song page's title is a plain one, not the scene's picker, and as
    // tall as it, so the header does not change height.
    expect(find.byType(LabScenePicker), findsNothing);
    final title = find.descendant(
      of: card('Play'),
      matching: find.text('Song'),
    );
    expect(title, findsNWidgets(2));
    expect(
      tester.getRect(title.first).top,
      closeTo(picker.top + labTitleInset, 1.5),
    );
    expect(
      tester.widget<Text>(title.first).style,
      FluentTheme.of(tester.element(title.first)).typography.subtitle,
    );
    // No pill, badge or bar of its own.
    expect(find.byType(ProgressBar), findsNothing);

    await tester.tap(find.text('Play').last);
    await tester.pump(const Duration(milliseconds: 150));
    expect(find.byType(LabPlayBody), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  for (final width in [1600.0, 1000.0, 700.0]) {
    testWidgets('the cards row keeps Scene, one splitter and Play at width '
        '$width', (tester) async {
      await pump(tester, Size(width, 900));
      await openSong(tester);
      await show(tester, LabSongInfo(profile: _profile(), song: _song()));
      expect(tester.takeException(), isNull);
      final scene = tester.getRect(card('Scene'));
      final play = tester.getRect(card('Play'));
      final splitter = find.byWidgetPredicate(
        (w) => w is LabSplitter && w.axis == Axis.horizontal,
      );
      expect(splitter, findsOneWidget);
      final gap = tester.getRect(splitter);
      expect(gap.left, closeTo(scene.right, 0.5));
      expect(play.left, closeTo(gap.right, 0.5));
      expect(play.right, closeTo(width - (width < 720 ? 8 : 14), 0.5));
      expect(play.width, greaterThanOrEqualTo(240 - 0.5));
      expect(find.byType(LabSplitter), findsNWidgets(2));
    });
  }

  for (final (name, size) in [
    ('upright', const Size(390, 844)),
    ('on its side', const Size(844, 390)),
  ]) {
    testWidgets('a phone $name shows the Song page in the cards page without '
        'overflow', (tester) async {
      await pump(tester, size);
      await openSong(tester);
      await show(tester, LabSongInfo(profile: _profile(), song: _song()));
      expect(tester.takeException(), isNull);
      expect(find.byType(LabSongBody), findsOneWidget);
      expect(card('Scene'), findsNothing);
      expect(find.byType(LabSplitter), findsNothing);
    });
  }

  testWidgets(
    'a kick roll adds a Roll row and leaves the Tempo row as it was',
    (tester) async {
      await pump(tester, _desktop);
      await openSong(tester);
      await show(
        tester,
        LabSongInfo(
          profile: _profile(
            bpm: 167,
            rolls: [_roll(), _roll(start: 10, end: 12), _roll(k: 2, bpm: 334)],
          ),
          song: _song(),
        ),
      );
      expect(field('~167 BPM (est.)  4/4'), findsOneWidget);
      expect(find.text('Roll'), findsOneWidget);
      expect(find.text('×4  661/min  2 spans'), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('one span reads 1 span; no roll adds no Roll row', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(rolls: [_roll()]),
        song: _song(),
      ),
    );
    expect(find.text('×4  661/min  1 span'), findsOneWidget);
    await show(tester, LabSongInfo(profile: _profile(), song: _song()));
    expect(find.text('Roll'), findsNothing);
  });

  for (final width in [390.0, 320.0]) {
    testWidgets('a kick roll does not overflow the Song page at $width', (
      tester,
    ) async {
      await pump(tester, Size(width, 844));
      await openSong(tester);
      await show(
        tester,
        LabSongInfo(
          profile: _profile(
            bpm: 167,
            rolls: [_roll(), _roll(start: 9, end: 12)],
          ),
          song: _song(),
        ),
      );
      expect(tester.takeException(), isNull);
      expect(find.text('×4  661/min  2 spans'), findsOneWidget);
      expect(field('~167 BPM (est.)  4/4'), findsOneWidget);
    });
  }

  testWidgets('no analysis: one line saying so', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    expect(find.text('No analysis for this song yet.'), findsOneWidget);
    expect(find.text('Tempo'), findsNothing);
    expect(find.textContaining('null'), findsNothing);
  });

  testWidgets('chart not ready, or the plan paused by a forced level', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(tester, LabSongInfo(song: _song()));
    expect(find.text('Chart'), findsOneWidget);
    expect(find.text('Not ready'), findsOneWidget);
    expect(find.text('Tempo'), findsNothing);
    // The tone still shows.
    expect(find.text('Mood'), findsOneWidget);

    lab.now.value = const VisualizerLabNow(
      effects: VisualizerLabEffects(cut: [], lens: []),
      forcedLevel: VisualizerLabLevel.b,
    );
    // The page reads the level as it builds: a new song shows it.
    await show(tester, LabSongInfo(song: _song(tone: false)));
    expect(find.text('Plan paused while the level is forced'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a level forced while a song shows with no profile pauses the '
      'page at once, and freeing it says Not ready again', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(tester, LabSongInfo(song: _song(tone: false)));
    expect(find.text('Not ready'), findsOneWidget);
    // No new song: only the readout changes.
    lab.now.value = const VisualizerLabNow(
      effects: VisualizerLabEffects(cut: [], lens: []),
      forcedLevel: VisualizerLabLevel.b,
    );
    await tester.pump();
    expect(find.text('Plan paused while the level is forced'), findsOneWidget);
    expect(find.text('Not ready'), findsNothing);
    lab.now.value = const VisualizerLabNow(
      effects: VisualizerLabEffects(cut: [], lens: []),
    );
    await tester.pump();
    expect(find.text('Not ready'), findsOneWidget);
    expect(find.text('Plan paused while the level is forced'), findsNothing);
  });

  testWidgets('no Semantic Tone: one Tone line, prior says DSP '
      'only', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(),
        song: const VisualizerSongInfo(
          tone: null,
          prior: VisualizerPriorStateDspOnly(),
        ),
      ),
    );
    expect(find.text('No Semantic Tone V2'), findsOneWidget);
    expect(find.text('DSP only'), findsOneWidget);
    expect(find.text('Mood'), findsNothing);
    expect(field('~128 BPM (est.)  4/4'), findsOneWidget);
    expect(field('Steady'), findsOneWidget);
  });

  testWidgets('at most four mood chips and five sound chips; an active '
      'channel is filled', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    final sounds = [
      for (final (i, v) in [0.9, 0.8, 0.7, 0.6, 0.45, 0.3, 0.2].indexed)
        VisualizerToneValue(name: 'instrument:inst$i', value: v),
    ];
    await show(
      tester,
      LabSongInfo(
        profile: _profile(),
        song: _song(tags: sounds),
      ),
    );
    // Five channels are on; the first four by score are shown (Night is not a
    // mood).
    expect(
      field('Relax 0.71  Mellow 0.60  Lounge 0.55  Upbeat 0.54'),
      findsOneWidget,
    );
    expect(field('Emotional'), findsNothing);
    expect(find.textContaining('Night', findRichText: true), findsNothing);
    expect(
      field('Inst0 90%  Inst1 80%  Inst2 70%  Inst3 60%  Inst4 45%'),
      findsOneWidget,
    );
    expect(field('Inst5'), findsNothing);

    // An active channel and a sound of one half or more are in the text color;
    // the rest are in the secondary one.
    final secondary = FluentTheme.of(
      tester.element(find.byType(LabSongBody)),
    ).resources.textFillColorSecondary;
    TextStyle? styleOf(String text) {
      TextStyle? found;
      final rich = tester.widget<RichText>(field(text).first);
      rich.text.visitChildren((span) {
        if (span is TextSpan && span.text == text) found = span.style;
        return true;
      });
      return found;
    }

    expect(styleOf('Relax 0.71')?.color, isNull);
    expect(styleOf('Inst0 90%')?.color, isNull);
    expect(styleOf('Inst4 45%')?.color, secondary);
  });

  testWidgets('with no channel on, two outlined mood chips still show', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(),
        song: _song(
          channels: [
            _channel('Relax', 0.3),
            _channel('Mellow', 0.2),
            _channel('Lounge', 0.1),
          ],
        ),
      ),
    );
    expect(field('Relax 0.30  Mellow 0.20'), findsOneWidget);
    expect(field('Lounge'), findsNothing);
  });

  testWidgets('drumless says so, not a share', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(tester, LabSongInfo(profile: _profile(drumless: true)));
    expect(find.text('Drumless'), findsOneWidget);
    expect(find.text('10%'), findsNothing);
    await show(tester, LabSongInfo(profile: _profile()));
    expect(find.text('Drumless'), findsNothing);
    expect(find.text('92%'), findsOneWidget);
  });

  testWidgets('a song shown at half its beat says so beside the true BPM', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(profile: _profile(bpm: 178, visualPaceDivisor: 2)),
    );
    expect(field('~178 BPM (est.)  4/4'), findsOneWidget);
    expect(field('1/2\u00d7 visual'), findsOneWidget);
    await show(tester, LabSongInfo(profile: _profile(bpm: 178)));
    expect(field('~178 BPM (est.)  4/4'), findsOneWidget);
    expect(field('visual'), findsNothing);
  });

  testWidgets('Shifting and Variable show when the profile says', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(state: VisualizerTempoState.shifting, variable: true),
      ),
    );
    expect(field('Shifting'), findsOneWidget);
    expect(field('Variable'), findsOneWidget);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(bpm: null, state: VisualizerTempoState.free),
      ),
    );
    expect(field('Free'), findsOneWidget);
    expect(field('Shifting'), findsNothing);
    expect(field('Variable'), findsNothing);
  });

  testWidgets('a 240 x 96 card scrolls the Song page rather than spill', (
    tester,
  ) async {
    await pump(tester, _desktop);
    lab.cardsHeight = 96;
    lab.setSceneWidth(5000);
    await tester.pump();
    await openSong(tester);
    await show(tester, LabSongInfo(profile: _profile(), song: _song()));
    expect(tester.takeException(), isNull);
    final play = tester.getRect(card('Play'));
    expect(play.width, closeTo(240, 0.5));
    expect(play.height, closeTo(96, 0.5));
    final lines = tester.state<ScrollableState>(
      find
          .descendant(of: card('Play'), matching: find.byType(Scrollable))
          .first,
    );
    expect(lines.position.maxScrollExtent, greaterThan(0));
  });

  testWidgets('the Song page ignores the frame readout: a new readout does '
      'not rebuild it', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(tester, LabSongInfo(profile: _profile(), song: _song()));
    final before = tester.widgetList<Text>(find.byType(Text)).length;
    final texts = [
      for (final t in tester.widgetList<Text>(find.byType(Text))) t,
    ];
    lab.now.value = const VisualizerLabNow(
      effects: VisualizerLabEffects(cut: [], lens: []),
    );
    await tester.pump();
    // The very same widgets are on show: nothing under the Song body rebuilt.
    final after = [
      for (final t in tester.widgetList<Text>(find.byType(Text))) t,
    ];
    expect(after.length, before);
    for (var i = 0; i < texts.length; i++) {
      expect(identical(after[i], texts[i]), isTrue, reason: 'text $i');
    }
  });

  testWidgets('the Tempo fields are one line of text, joined by two spaces', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(
          state: VisualizerTempoState.shifting,
          variable: true,
          visualPaceDivisor: 2,
        ),
        song: _song(),
      ),
    );
    expect(
      field(
        '~128 BPM (est.)  4/4  1/2\u00d7 visual  Shifting  Variable  conf 0.82',
      ),
      findsOneWidget,
    );
  });

  testWidgets('the Tempo line carries the meter; Free is not said twice', (
    tester,
  ) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(tester, LabSongInfo(profile: _profile(bpm: 168)));
    expect(field('~168 BPM (est.)  4/4'), findsOneWidget);
    expect(find.text('Meter'), findsNothing);
    await show(
      tester,
      const LabSongInfo(
        profile: VisualizerSongProfile(
          bpm: 90,
          tempoState: VisualizerTempoState.free,
          meter: null,
          meterVariable: false,
          drumWeight: 0.5,
          drumless: false,
          visualPaceDivisor: 1,
          kickRolls: [],
        ),
      ),
    );
    expect(field('~90 BPM (est.)'), findsOneWidget);
    expect(field('Free'), findsOneWidget);
  });

  testWidgets('a roll that ends before it starts, or is not finite, adds no '
      'Roll row', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    await show(
      tester,
      LabSongInfo(
        profile: _profile(
          rolls: [
            _roll(start: 5, end: 3),
            _roll(start: double.nan, end: 8),
          ],
        ),
      ),
    );
    expect(find.text('Roll'), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Prior says no code name and no weak warning', (tester) async {
    await pump(tester, _desktop);
    await openSong(tester);
    Future<void> prior(VisualizerPriorState p, {bool tone = true}) => show(
      tester,
      LabSongInfo(
        profile: _profile(),
        song: VisualizerSongInfo(tone: tone ? _song().tone : null, prior: p),
      ),
    );
    await prior(
      const VisualizerPriorStateGiven(
        acousticSolo: 0.7,
        confidence: 0.8,
        used: true,
      ),
    );
    expect(field('Semantic Tone V2  drumless prior'), findsOneWidget);
    expect(find.textContaining('acoustic_solo'), findsNothing);
    await prior(
      const VisualizerPriorStateGiven(
        acousticSolo: 0.1,
        confidence: 0.8,
        used: false,
      ),
    );
    expect(field('Semantic Tone V2  no prior'), findsNothing);
    expect(field('Semantic Tone V2'), findsOneWidget);
    expect(field('weak'), findsNothing);
    expect(field('drumless prior'), findsNothing);
    await prior(const VisualizerPriorStateDspOnly());
    expect(field('Semantic Tone V2  no prior'), findsOneWidget);
    await prior(const VisualizerPriorStateDspOnly(), tone: false);
    expect(find.text('DSP only'), findsOneWidget);
  });

  group('small rooms', () {
    const tones = [
      'valence',
      'arousal',
      'energy',
      'danceability',
      'acousticness',
      'instrumentalness',
    ];

    LabSongInfo info({double bpm = 128}) => LabSongInfo(
      profile: _profile(bpm: bpm),
      song: _song(
        tags: const [
          VisualizerToneValue(name: 'instrument:piano', value: 0.9),
          VisualizerToneValue(name: 'genre:jazz', value: 0.8),
        ],
      ),
    );

    for (final (width, scale) in [(320.0, 1.0), (320.0, 2.0), (1600.0, 2.0)]) {
      testWidgets(
        'the Song page does not overflow at $width px, text x$scale',
        (tester) async {
          await pump(tester, Size(width, 700), textScale: scale);
          await openSong(tester);
          await show(tester, info());
          expect(tester.takeException(), isNull);
          if (scale > 1) expect(field('Piano 90%'), findsOneWidget);
        },
      );
    }

    testWidgets('the tone axes are one line of text, in the secondary color '
        'with the value in the text color', (tester) async {
      await pump(tester, _desktop);
      await openSong(tester);
      await show(tester, info());
      for (final name in tones) {
        final label = name[0].toUpperCase() + name.substring(1);
        expect(field('$label 50%'), findsOneWidget, reason: label);
      }
      expect(tester.takeException(), isNull);
    });

    testWidgets('values that are not finite show a dash and do not throw', (
      tester,
    ) async {
      await pump(tester, _desktop);
      await openSong(tester);
      const nan = double.nan;
      const inf = double.infinity;
      await show(
        tester,
        LabSongInfo(
          profile: VisualizerSongProfile(
            bpm: nan,
            tempoState: VisualizerTempoState.steady,
            tempoConfidence: inf,
            meter: '4/4',
            meterVariable: false,
            feelHz: nan,
            dynamics: inf,
            lraLu: nan,
            drumWeight: nan,
            drumless: false,
            visualPaceDivisor: 1,
            percussive: nan,
            kickRolls: [],
          ),
          song: _song(
            channels: [_channel('Relax', nan), _channel('Mellow', inf)],
            tags: const [
              VisualizerToneValue(name: 'instrument:piano', value: nan),
              VisualizerToneValue(name: 'genre:jazz', value: inf),
            ],
          ),
        ),
      );
      expect(tester.takeException(), isNull);
      expect(field('— BPM  4/4'), findsOneWidget);
      expect(find.text('— Hz'), findsOneWidget);
      expect(find.text('H —  P —'), findsOneWidget);
      // Tags and channels that are not finite are left out.
      expect(field('Piano'), findsNothing);
      expect(field('Jazz'), findsNothing);
      expect(field('—%'), findsNothing);
    });
  });
}
