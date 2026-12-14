import 'dart:ui' show PointerDeviceKind;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/utils/dialogs/settings/show_language_picker_dialog.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/settings/settings_action_block.dart';
import 'package:rune/widgets/settings/settings_block.dart';
import 'package:rune/widgets/settings/settings_box_combo_box.dart';
import 'package:rune/widgets/settings/settings_box_toggle.dart';
import 'package:rune/widgets/settings/settings_column_flow.dart';
import 'package:rune/widgets/settings/settings_group.dart';
import 'package:rune/widgets/settings/settings_scroll_view.dart';
import 'package:rune/widgets/smooth_horizontal_scroll.dart';

Widget _buildResponsiveApp(Widget child) {
  final sizes = ScreenSizeProvider.withWriter(null, (_) async {});
  return MultiProvider(
    providers: [
      ChangeNotifierProvider<ScreenSizeProvider>.value(value: sizes),
      ChangeNotifierProvider<ResponsiveProvider>(
        create: (_) => ResponsiveProvider(sizes, () async => null),
      ),
    ],
    child: FluentApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: ScaffoldPage(
        padding: EdgeInsets.zero,
        content: child,
      ),
    ),
  );
}

const _longEnglishSubtitle =
    'This is an intentionally long multi-line settings description covering '
    'playback buffering, crossfade transitions, gapless decoding, and '
    'hardware output routing so narrow and wide viewports both wrap cleanly.';

const _denseMultiLineSubtitle =
    'Automatically synchronize library metadata, lossless audio fingerprints, '
    'smart playlist rules, equalizer presets, and high-resolution cover art '
    'caches across connected desktop and mobile devices without interrupting '
    'active playback sessions.';

const _swatchColors = <Color>[
  Color(0xFF0078D4),
  Color(0xFF107C10),
  Color(0xFFD83B01),
  Color(0xFFE3008C),
  Color(0xFF5C2D91),
  Color(0xFF008272),
  Color(0xFFFFB900),
  Color(0xFF737373),
  Color(0xFF498205),
  Color(0xFF00B7C3),
];

Widget _buildRealisticSettingsPage() {
  return SettingsScrollView(
    children: [
      SettingsGroup(
        title: 'Playback',
        children: [
          SettingsBoxToggle(
            title: 'Adaptive Switching',
            subtitle: _longEnglishSubtitle,
            value: true,
            onChanged: (_) {},
          ),
          SettingsBoxComboBox<String>(
            title: 'Queue Mode',
            subtitle: _denseMultiLineSubtitle,
            value: 'next',
            items: const [
              SettingsBoxComboBoxItem(value: 'next', title: 'Play Next'),
              SettingsBoxComboBoxItem(value: 'end', title: 'Add to End'),
              SettingsBoxComboBoxItem(
                value: 'replace',
                title: 'Replace Active Queue',
              ),
            ],
            onChanged: (_) {},
          ),
          SettingsBlock(
            title: 'Playback Modes',
            subtitle: _longEnglishSubtitle,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Checkbox(
                  checked: true,
                  onChanged: (_) {},
                  content: const Text('Sequential'),
                ),
                const SizedBox(height: 6),
                Checkbox(
                  checked: true,
                  onChanged: (_) {},
                  content: const Text('Repeat all'),
                ),
                const SizedBox(height: 6),
                Checkbox(
                  checked: false,
                  onChanged: (_) {},
                  content: const Text('Shuffle'),
                ),
              ],
            ),
          ),
          SettingsActionBlock(
            title: 'Reset Audio Cache',
            subtitle: _denseMultiLineSubtitle,
            buttonLabel: 'Clear cache',
            onPressed: () {},
          ),
        ],
      ),
      SettingsGroup(
        title: 'Appearance',
        children: [
          SettingsBlock(
            title: 'Accent Color',
            subtitle: _denseMultiLineSubtitle,
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final color in _swatchColors)
                  Container(
                    width: 28,
                    height: 28,
                    decoration: BoxDecoration(
                      color: color,
                      borderRadius: BorderRadius.circular(4),
                    ),
                  ),
              ],
            ),
          ),
          SettingsBoxToggle(
            title: 'Dynamic Cover Accent',
            subtitle: _longEnglishSubtitle,
            value: false,
            onChanged: (_) {},
          ),
        ],
      ),
    ],
  );
}

class _BuildCounter extends StatelessWidget {
  const _BuildCounter({
    required this.onBuild,
    required this.child,
  });

  final VoidCallback onBuild;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    onBuild();
    return child;
  }
}

void main() {
  setUpAll(() {
    SettingsManager.useInMemoryForTesting();
  });

  group('Multi-breakpoint overflow & wrapping', () {
    testWidgets('300x600 zune uses vertical scroll with zero overflow', (
      tester,
    ) async {
      final errors = <FlutterErrorDetails>[];
      final previousOnError = FlutterError.onError;
      FlutterError.onError = (details) {
        errors.add(details);
        previousOnError?.call(details);
      };
      addTearDown(() => FlutterError.onError = previousOnError);

      tester.view.physicalSize = const Size(300, 600);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        _buildResponsiveApp(_buildRealisticSettingsPage()),
      );
      await tester.pump(const Duration(seconds: 2));

      expect(tester.takeException(), isNull);
      expect(errors, isEmpty);
      expect(find.byType(SmoothHorizontalScroll), findsNothing);

      final scrollView = tester.widget<SingleChildScrollView>(
        find.byType(SingleChildScrollView),
      );
      expect(scrollView.scrollDirection, Axis.vertical);

      final subtitle = tester.widget<Text>(
        find.text(_longEnglishSubtitle).first,
      );
      expect(subtitle.softWrap, isTrue);
      expect(subtitle.overflow, isNull);
    });

    testWidgets(
      '390x844 phone uses horizontal scroll with 294px clamped columns',
      (tester) async {
        final errors = <FlutterErrorDetails>[];
        final previousOnError = FlutterError.onError;
        FlutterError.onError = (details) {
          errors.add(details);
          previousOnError?.call(details);
        };
        addTearDown(() => FlutterError.onError = previousOnError);

        tester.view.physicalSize = const Size(390, 844);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await tester.pumpWidget(
          _buildResponsiveApp(_buildRealisticSettingsPage()),
        );
        await tester.pump(const Duration(seconds: 2));

        expect(tester.takeException(), isNull);
        expect(errors, isEmpty);
        expect(find.byType(SmoothHorizontalScroll), findsOneWidget);

        final scrollView = tester.widget<SingleChildScrollView>(
          find.byType(SingleChildScrollView),
        );
        expect(scrollView.scrollDirection, Axis.horizontal);

        final flows = tester
            .widgetList<SettingsColumnFlow>(find.byType(SettingsColumnFlow))
            .toList();
        expect(flows, isNotEmpty);
        for (final flow in flows) {
          expect(flow.columnWidth, closeTo(294.0, 0.01));
        }

        // Verify next column or group peeks into the 390px viewport.
        final firstGroupRect = tester.getRect(
          find.byType(SettingsGroup).first,
        );
        expect(firstGroupRect.left, lessThan(390.0));
        expect(firstGroupRect.right, greaterThan(300.0));
      },
    );

    testWidgets(
      '768x1024 tablet uses horizontal scroll with 320px columns',
      (tester) async {
        final errors = <FlutterErrorDetails>[];
        final previousOnError = FlutterError.onError;
        FlutterError.onError = (details) {
          errors.add(details);
          previousOnError?.call(details);
        };
        addTearDown(() => FlutterError.onError = previousOnError);

        tester.view.physicalSize = const Size(768, 1024);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await tester.pumpWidget(
          _buildResponsiveApp(_buildRealisticSettingsPage()),
        );
        await tester.pump(const Duration(seconds: 2));

        expect(tester.takeException(), isNull);
        expect(errors, isEmpty);
        expect(find.byType(SmoothHorizontalScroll), findsOneWidget);

        final scrollView = tester.widget<SingleChildScrollView>(
          find.byType(SingleChildScrollView),
        );
        expect(scrollView.scrollDirection, Axis.horizontal);

        final flows = tester
            .widgetList<SettingsColumnFlow>(find.byType(SettingsColumnFlow))
            .toList();
        expect(flows, isNotEmpty);
        for (final flow in flows) {
          expect(flow.columnWidth, 320.0);
        }
      },
    );

    testWidgets(
      '1440x900 desktop uses horizontal scroll with 320px columns',
      (tester) async {
        final errors = <FlutterErrorDetails>[];
        final previousOnError = FlutterError.onError;
        FlutterError.onError = (details) {
          errors.add(details);
          previousOnError?.call(details);
        };
        addTearDown(() => FlutterError.onError = previousOnError);

        tester.view.physicalSize = const Size(1440, 900);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await tester.pumpWidget(
          _buildResponsiveApp(_buildRealisticSettingsPage()),
        );
        await tester.pump(const Duration(seconds: 2));

        expect(tester.takeException(), isNull);
        expect(errors, isEmpty);
        expect(find.byType(SmoothHorizontalScroll), findsOneWidget);

        final scrollView = tester.widget<SingleChildScrollView>(
          find.byType(SingleChildScrollView),
        );
        expect(scrollView.scrollDirection, Axis.horizontal);

        final flows = tester
            .widgetList<SettingsColumnFlow>(find.byType(SettingsColumnFlow))
            .toList();
        expect(flows, isNotEmpty);
        for (final flow in flows) {
          expect(flow.columnWidth, 320.0);
        }
      },
    );
  });

  group('Zero-rebuild hover performance', () {
    testWidgets(
      'pointer hover across SettingsBlock and SettingsBoxToggle triggers zero rebuilds',
      (tester) async {
        tester.view.physicalSize = const Size(1280, 800);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        var blockBuildCount = 0;
        var toggleBuildCount = 0;
        const blockKey = Key('hover-settings-block');
        const toggleKey = Key('hover-settings-toggle');

        await tester.pumpWidget(
          _buildResponsiveApp(
            Padding(
              padding: const EdgeInsets.all(24),
              child: SizedBox(
                width: 320,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    _BuildCounter(
                      onBuild: () => blockBuildCount++,
                      child: const SettingsBlock(
                        key: blockKey,
                        title: 'Hover Test Block',
                        subtitle: 'Static block should never rebuild on hover.',
                        child: Text('Static content'),
                      ),
                    ),
                    const SizedBox(height: 20),
                    _BuildCounter(
                      onBuild: () => toggleBuildCount++,
                      child: SettingsBoxToggle(
                        key: toggleKey,
                        title: 'Hover Test Toggle',
                        subtitle:
                            'Toggle block should not rebuild container on hover.',
                        value: true,
                        onChanged: (_) {},
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
        await tester.pump();

        expect(blockBuildCount, 1);
        expect(toggleBuildCount, 1);
        expect(
          find.descendant(
            of: find.byKey(blockKey),
            matching: find.byType(AnimatedContainer),
          ),
          findsNothing,
        );

        final gesture = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
        );
        addTearDown(gesture.removePointer);

        await gesture.addPointer(location: Offset.zero);
        await tester.pump();

        // Sweep across SettingsBlock
        await gesture.moveTo(tester.getCenter(find.byKey(blockKey)));
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 100));

        // Sweep across SettingsBoxToggle
        await gesture.moveTo(tester.getCenter(find.byKey(toggleKey)));
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 100));

        // Move off both widgets
        await gesture.moveTo(const Offset(2, 2));
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 100));

        expect(blockBuildCount, 1);
        expect(toggleBuildCount, 1);
        expect(tester.takeException(), isNull);
      },
    );
  });

  group('Single-pass layout & dynamic height reflow', () {
    testWidgets(
      'SettingsColumnFlow lays out 12 mixed-height children in one frame and reflows 900 -> 500 -> 900',
      (tester) async {
        const heights = <double>[
          90,
          140,
          110,
          180,
          75,
          130,
          160,
          95,
          120,
          150,
          85,
          170,
        ];
        final availableHeight = ValueNotifier<double>(900);
        addTearDown(availableHeight.dispose);

        await tester.pumpWidget(
          Directionality(
            textDirection: TextDirection.ltr,
            child: Align(
              alignment: Alignment.topLeft,
              child: ValueListenableBuilder<double>(
                valueListenable: availableHeight,
                builder: (context, height, _) {
                  return SettingsColumnFlow(
                    columnWidth: 320,
                    availableHeight: height,
                    itemSpacing: 20,
                    columnSpacing: 28,
                    children: [
                      for (var i = 0; i < heights.length; i++)
                        SizedBox(
                          key: ValueKey('flow-child-$i'),
                          height: heights[i],
                        ),
                    ],
                  );
                },
              ),
            ),
          ),
        );

        expect(tester.takeException(), isNull);

        final flowBox = tester.renderObject<RenderBox>(
          find.byType(SettingsColumnFlow),
        );
        final initialSize = flowBox.size;
        expect(initialSize.width.isFinite, isTrue);
        expect(initialSize.height.isFinite, isTrue);
        expect(initialSize.width, greaterThan(320));
        expect(initialSize.height, lessThanOrEqualTo(900));

        final initialLastOffset = tester.getTopLeft(
          find.byKey(const ValueKey('flow-child-11')),
        );
        expect(initialLastOffset.dx, greaterThan(0));

        // Shrink height: 900 -> 500 (must reflow into more columns)
        availableHeight.value = 500;
        await tester.pump();
        expect(tester.takeException(), isNull);

        final compactSize = flowBox.size;
        expect(compactSize.width.isFinite, isTrue);
        expect(compactSize.height, lessThanOrEqualTo(500));
        expect(compactSize.width, greaterThan(initialSize.width));

        // Restore height: 500 -> 900 (must return to exact initial layout)
        availableHeight.value = 900;
        await tester.pump();
        expect(tester.takeException(), isNull);

        expect(flowBox.size, initialSize);
        expect(
          tester.getTopLeft(find.byKey(const ValueKey('flow-child-11'))),
          initialLastOffset,
        );
      },
    );
  });

  group('Modal dialog overflow check', () {
    Future<void> verifyLanguageDialogAtViewport(
      WidgetTester tester,
      Size viewport,
    ) async {
      final errors = <FlutterErrorDetails>[];
      final previousOnError = FlutterError.onError;
      FlutterError.onError = (details) {
        errors.add(details);
        previousOnError?.call(details);
      };
      addTearDown(() => FlutterError.onError = previousOnError);

      tester.view.physicalSize = viewport;
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(
        _buildResponsiveApp(
          Builder(
            builder: (context) => Center(
              child: Button(
                key: const Key('open-language-dialog'),
                onPressed: () => showLanguagePickerDialog(context),
                child: const Text('Open Language'),
              ),
            ),
          ),
        ),
      );
      await tester.pump(const Duration(seconds: 1));

      await tester.tap(find.byKey(const Key('open-language-dialog')));
      await tester.pump(const Duration(milliseconds: 400));

      expect(tester.takeException(), isNull);
      expect(errors, isEmpty);
      expect(find.byType(ContentDialog), findsOneWidget);

      final dialogRect = tester.getRect(find.byType(ContentDialog));
      expect(dialogRect.left, greaterThanOrEqualTo(0));
      expect(dialogRect.top, greaterThanOrEqualTo(0));
      expect(dialogRect.right, lessThanOrEqualTo(viewport.width));
      expect(dialogRect.bottom, lessThanOrEqualTo(viewport.height));

      // Close cleanly so no open route or animation lingers.
      final closeButton = find.descendant(
        of: find.byType(ContentDialog),
        matching: find.byType(Button),
      );
      expect(closeButton, findsOneWidget);
      await tester.tap(closeButton);
      await tester.pump(const Duration(milliseconds: 400));

      expect(find.byType(ContentDialog), findsNothing);
      expect(tester.takeException(), isNull);
      expect(errors, isEmpty);
    }

    testWidgets(
      'showLanguagePickerDialog renders without overflow on 390x844 phone',
      (tester) async {
        await verifyLanguageDialogAtViewport(tester, const Size(390, 844));
      },
    );

    testWidgets(
      'showLanguagePickerDialog renders without overflow on 1280x800 desktop',
      (tester) async {
        await verifyLanguageDialogAtViewport(tester, const Size(1280, 800));
      },
    );
  });
}
