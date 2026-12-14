import 'package:fluent_ui/fluent_ui.dart';
// ignore: deprecated_member_use
import 'package:flutter/material.dart' as material;
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/utils/dialogs/mix/config/recommend_select_items.dart';
import 'package:rune/utils/dialogs/mix/config/semantic_tag_vocab.dart';
import 'package:rune/utils/dialogs/mix/utils/mix_editor_data.dart';
import 'package:rune/utils/dialogs/mix/utils/select_input_controller.dart';
import 'package:rune/utils/dialogs/mix/utils/tone_range_controller.dart';
import 'package:rune/utils/dialogs/mix/widgets/mix_editor.dart';
import 'package:rune/utils/dialogs/mix/widgets/mix_editor_controller.dart';
import 'package:rune/utils/dialogs/mix/widgets/select_input_section.dart';

class _FakeResponsive extends ChangeNotifier implements ResponsiveProvider {
  final bool mini;

  _FakeResponsive({required this.mini});

  @override
  bool smallerOrEqualTo(DeviceType type, [bool autoOrientation = true]) => mini;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Mix _dummyMix({String name = 'Test Mix', String group = 'Custom'}) {
  return Mix(
    id: 1,
    name: name,
    group: group,
    mode: PlaybackMode.repeatAll,
    locked: false,
  );
}

void main() {
  group('MixEditorData P4 round-trip serialization', () {
    test('round-trips pipe::station and pipe::recommend mutually exclusively', () {
      final stationData = queryToMixEditorDataSync(_dummyMix(), [
        ('pipe::limit', '50'),
        ('pipe::station', 'morning'),
      ]);
      expect(stationData.recommendation, 'station:morning');
      expect(mixEditorDataToQuery(stationData), [
        ('pipe::limit', '50'),
        ('pipe::station', 'morning'),
      ]);

      final recommendData = queryToMixEditorDataSync(_dummyMix(), [
        ('pipe::recommend', '3'),
      ]);
      expect(recommendData.recommendation, 'recommend:3');
      expect(mixEditorDataToQuery(recommendData), [('pipe::recommend', '3')]);

      final allRecommendData = queryToMixEditorDataSync(_dummyMix(), [
        ('pipe::recommend', '-1'),
      ]);
      expect(allRecommendData.recommendation, 'recommend:-1');
      expect(mixEditorDataToQuery(allRecommendData), [
        ('pipe::recommend', '-1'),
      ]);
    });

    test('supports read-only legacy pipe::semantic_tone fallback', () {
      final legacyData = queryToMixEditorDataSync(_dummyMix(), [
        ('pipe::semantic_tone', 'midnight,0.5'),
      ]);
      expect(legacyData.recommendation, 'station:midnight');
      expect(mixEditorDataToQuery(legacyData), [('pipe::station', 'midnight')]);
    });

    test('round-trips filter::tag.* and unqualified filter::tag', () {
      final data = queryToMixEditorDataSync(_dummyMix(), [
        ('filter::tag.mood', 'happy'),
        ('filter::tag.genre', 'synthwave'),
        ('filter::tag.instrument', 'piano'),
        ('filter::tag', 'ambient'),
      ]);
      expect(data.semanticTags, const [
        SemanticTagSelection(kind: 'mood', term: 'happy'),
        SemanticTagSelection(kind: 'genre', term: 'synthwave'),
        SemanticTagSelection(kind: 'instrument', term: 'piano'),
        SemanticTagSelection(term: 'ambient'),
      ]);
      expect(mixEditorDataToQuery(data), [
        ('filter::tag.mood', 'happy'),
        ('filter::tag.genre', 'synthwave'),
        ('filter::tag.instrument', 'piano'),
        ('filter::tag', 'ambient'),
      ]);
    });

    test('omits untouched tone sliders and emits only narrowed bounds', () {
      final untouched = queryToMixEditorDataSync(_dummyMix(), []);
      expect(untouched.toneRanges.hasActiveFilters, isFalse);
      expect(mixEditorDataToQuery(untouched), isEmpty);

      final partial = queryToMixEditorDataSync(_dummyMix(), [
        ('filter::tone.energy.min', '0.35'),
        ('filter::tone.valence.max', '0.80'),
        ('filter::tone.instrumentalness.min', '0.50'),
        ('filter::tone.bpm.min', '90'),
        ('filter::tone.bpm.max', '140'),
      ]);
      expect(partial.toneRanges.hasActiveFilters, isTrue);
      expect(mixEditorDataToQuery(partial), [
        ('filter::tone.energy.min', '0.35'),
        ('filter::tone.valence.max', '0.80'),
        ('filter::tone.instrumentalness.min', '0.50'),
        ('filter::tone.bpm.min', '90'),
        ('filter::tone.bpm.max', '140'),
      ]);
    });

    test('MixEditorController setData and getData preserve all P4 fields', () {
      final controller = MixEditorController();
      addTearDown(controller.dispose);

      final initial = MixEditorData(
        title: 'Night Drive',
        group: 'Vibes',
        limit: 40,
        mode: PlaybackMode.shuffle,
        recommendation: 'station:night',
        semanticTags: const [
          SemanticTagSelection(kind: 'genre', term: 'synthwave'),
          SemanticTagSelection(kind: 'mood', term: 'dream'),
        ],
        toneRanges: const ToneRangesData(
          energy: ToneAxisRange.unit(min: 0.4, max: 0.9),
          bpm: ToneAxisRange.bpm(min: 100, max: 130),
        ),
        sortBy: 'default',
        sortOrder: true,
        likedOnly: false,
      );

      controller.setData(initial);
      final roundTripped = controller.getData();

      expect(roundTripped.recommendation, 'station:night');
      expect(roundTripped.semanticTags, initial.semanticTags);
      expect(roundTripped.toneRanges, initial.toneRanges);
    });

    test('ToneRangeController normalizes inverted min > max and clamps bounds', () {
      final controller = ToneRangeController();
      addTearDown(controller.dispose);

      controller.updateEnergy(0.85, 0.25);
      expect(controller.value.energy.min, closeTo(0.25, 1e-6));
      expect(controller.value.energy.max, closeTo(0.85, 1e-6));

      controller.updateBpm(180, 90);
      expect(controller.value.bpm.min, closeTo(90, 1e-6));
      expect(controller.value.bpm.max, closeTo(180, 1e-6));

      controller.updateValence(1.5, -0.2);
      expect(controller.value.valence.min, closeTo(0.0, 1e-6));
      expect(controller.value.valence.max, closeTo(1.0, 1e-6));
    });
  });

  group('Semantic tag vocab and noisy tag filtering', () {
    test('prioritizes library tags and hides noisy MTG tags by default', () {
      final suggestions = buildSemanticTagSuggestions(
        libraryFrequencies: [
          SemanticTagFrequency(kind: 'mood', term: 'corporate', count: 99),
          SemanticTagFrequency(kind: 'genre', term: 'shoegaze', count: 42),
          SemanticTagFrequency(kind: 'instrument', term: 'cello', count: 15),
        ],
      );

      expect(suggestions.first, const SemanticTagSelection(kind: 'genre', term: 'shoegaze'));
      expect(suggestions[1], const SemanticTagSelection(kind: 'instrument', term: 'cello'));

      for (final noisy in kHiddenNoisySemanticTags) {
        expect(
          suggestions.any((tag) => tag.term == noisy),
          isFalse,
          reason: '$noisy should be hidden by default',
        );
      }
    });

    test('shows noisy MTG tags when explicitly searched or already selected', () {
      final searched = buildSemanticTagSuggestions(
        libraryFrequencies: [
          SemanticTagFrequency(kind: 'mood', term: 'corporate', count: 5),
        ],
        query: 'corp',
      );
      expect(
        searched.any((tag) => tag.term == 'corporate'),
        isTrue,
      );

      final withSelected = buildSemanticTagSuggestions(
        libraryFrequencies: const [],
        selectedTags: const [
          SemanticTagSelection(kind: 'mood', term: 'trailer'),
        ],
      );
      expect(
        withSelected.any((tag) => tag.term == 'trailer'),
        isTrue,
      );
    });

    test('V2 semantic tag vocab has exact (59, 64, 32) head sizes and V2 moods', () {
      expect(kSemanticMoodTags.length, 59);
      expect(kSemanticGenreTags.length, 64);
      expect(kSemanticInstrumentTags.length, 32);

      for (final removed in [
        'corporate',
        'advertising',
        'commercial',
        'trailer',
        'documentary',
        'background',
        'movie',
        'ambiental',
        'game',
      ]) {
        expect(
          kSemanticMoodTags.contains(removed),
          isFalse,
          reason: 'Legacy V1 mood "$removed" must not be in V2 kSemanticMoodTags',
        );
      }

      for (final added in [
        'atmospheric',
        'peaceful',
        'acoustic',
        'minimal',
        'abstract',
        'horror',
        'comedy',
        'spiritual',
        'nostalgic',
      ]) {
        expect(
          kSemanticMoodTags.contains(added),
          isTrue,
          reason: 'V2 mood "$added" must be present in kSemanticMoodTags',
        );
      }
    });
  });

  group('Grouped recommendation dropdown and MixEditor rendering', () {
    testWidgets('grouped dropdown renders non-selectable headers', (tester) async {
      final controller = SelectInputController('');
      addTearDown(controller.dispose);

      await tester.pumpWidget(
        FluentApp(
          locale: const Locale('en'),
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: ScaffoldPage(
            content: SizedBox(
              width: 340,
              child: SelectInputSection(
                title: 'Recommendation',
                defaultValue: '',
                controller: controller,
                items: recommendSelectItems,
              ),
            ),
          ),
        ),
      );

      await tester.tap(find.byType(ComboBox<String>));
      await tester.pumpAndSettle();

      expect(find.text('Semantic stations'), findsOneWidget);

      // Tapping a disabled header must not close or change selection.
      await tester.tap(find.text('Semantic stations'));
      await tester.pumpAndSettle();
      expect(controller.selectedValue, '');

      // Tapping a station item selects it cleanly.
      await tester.tap(find.text('Morning'));
      await tester.pumpAndSettle();
      expect(controller.selectedValue, 'station:morning');

      // Re-open and scroll to Legacy acoustic header.
      await tester.tap(find.byType(ComboBox<String>));
      await tester.pumpAndSettle();
      await tester.scrollUntilVisible(
        find.text('Legacy acoustic'),
        200,
        scrollable: find.byType(Scrollable).last,
      );
      expect(find.text('Legacy acoustic'), findsOneWidget);

      await tester.tap(find.text('Legacy acoustic'));
      await tester.pumpAndSettle();
      expect(controller.selectedValue, 'station:morning');
    });

    for (final isMini in [false, true]) {
      testWidgets(
        'MixEditor renders cleanly with collapsed Audio feel in ${isMini ? 'Zune mini' : 'desktop'} mode',
        (tester) async {
          final controller = MixEditorController();
          addTearDown(controller.dispose);

          await tester.pumpWidget(
            ChangeNotifierProvider<ResponsiveProvider>(
              create: (_) => _FakeResponsive(mini: isMini),
              child: FluentApp(
                locale: const Locale('en'),
                localizationsDelegates: AppLocalizations.localizationsDelegates,
                supportedLocales: AppLocalizations.supportedLocales,
                home: ScaffoldPage(
                  content: SizedBox(
                    width: isMini ? 240 : 380,
                    height: 600,
                    child: MixEditor(
                      controller: controller,
                      initialSuggestions: (_) async => [],
                      groupSuggestions: () async => [],
                      semanticTagFrequencies: () async => [
                        SemanticTagFrequency(
                          kind: 'mood',
                          term: 'dream',
                          count: 10,
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          );
          await tester.pumpAndSettle();

          await tester.scrollUntilVisible(
            find.text('Semantic tags'),
            200,
            scrollable: find.byType(Scrollable).first,
          );
          expect(find.text('Semantic tags'), findsOneWidget);

          await tester.scrollUntilVisible(
            find.text('Audio feel'),
            200,
            scrollable: find.byType(Scrollable).first,
          );
          expect(find.text('Audio feel'), findsOneWidget);

          // Default-collapsed: Expander is initially collapsed.
          expect(
            tester.state<ExpanderState>(find.byType(Expander)).isExpanded,
            isFalse,
          );
          expect(find.text('Energy').hitTestable(), findsNothing);

          // Expand Audio feel.
          await tester.tap(find.text('Audio feel'));
          await tester.pumpAndSettle();
          expect(
            tester.state<ExpanderState>(find.byType(Expander)).isExpanded,
            isTrue,
          );
          await tester.scrollUntilVisible(
            find.text('Tempo (BPM)'),
            200,
            scrollable: find.byType(Scrollable).first,
          );

          expect(find.byType(material.RangeSlider), findsNWidgets(4));
          expect(find.text('Energy'), findsOneWidget);
          expect(find.text('Mood'), findsOneWidget);
          expect(find.text('Instrumentalness'), findsOneWidget);
          expect(find.text('Tempo (BPM)'), findsOneWidget);

          // Internal axes must remain unexposed.
          expect(find.textContaining('feel_hz'), findsNothing);
          expect(find.textContaining('bpm_confidence'), findsNothing);
          expect(tester.takeException(), isNull);
        },
      );
    }
  });
}
