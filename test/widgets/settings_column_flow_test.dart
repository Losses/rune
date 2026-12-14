import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/widgets/settings/settings_action_block.dart';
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

void main() {
  group('SettingsColumnFlow', () {
    testWidgets(
      'flows children into multiple columns when availableHeight is exceeded',
      (tester) async {
        const key1 = Key('item-1');
        const key2 = Key('item-2');
        const key3 = Key('item-3');
        const key4 = Key('item-4');

        await tester.pumpWidget(
          const Directionality(
            textDirection: TextDirection.ltr,
            child: Align(
              alignment: Alignment.topLeft,
              child: SettingsColumnFlow(
                columnWidth: 200,
                availableHeight: 230,
                itemSpacing: 20,
                columnSpacing: 28,
                children: [
                  SizedBox(key: key1, height: 100),
                  SizedBox(key: key2, height: 100),
                  SizedBox(key: key3, height: 120),
                  SizedBox(key: key4, height: 80),
                ],
              ),
            ),
          ),
        );

        final flowBox = tester.renderObject<RenderBox>(
          find.byType(SettingsColumnFlow),
        );
        // Column 1: item-1 (0..100) + 20 + item-2 (120..220) <= 230.
        // Column 2: item-3 (0..120) + 20 + item-4 (140..220) <= 230.
        expect(flowBox.size, const Size(200 + 28 + 200, 220));

        expect(tester.getTopLeft(find.byKey(key1)), const Offset(0, 0));
        expect(tester.getTopLeft(find.byKey(key2)), const Offset(0, 120));
        expect(tester.getTopLeft(find.byKey(key3)), const Offset(228, 0));
        expect(tester.getTopLeft(find.byKey(key4)), const Offset(228, 140));
        expect(tester.getSize(find.byKey(key1)), const Size(200, 100));
        expect(tester.getSize(find.byKey(key3)), const Size(200, 120));
      },
    );

    testWidgets(
      'stacks vertically in a single column when availableHeight is infinite',
      (tester) async {
        const key1 = Key('v-1');
        const key2 = Key('v-2');
        const key3 = Key('v-3');

        await tester.pumpWidget(
          const Directionality(
            textDirection: TextDirection.ltr,
            child: Align(
              alignment: Alignment.topLeft,
              child: SizedBox(
                width: 280,
                child: SettingsColumnFlow(
                  columnWidth: double.infinity,
                  availableHeight: double.infinity,
                  itemSpacing: 16,
                  columnSpacing: 28,
                  children: [
                    SizedBox(key: key1, height: 60),
                    SizedBox(key: key2, height: 90),
                    SizedBox(key: key3, height: 50),
                  ],
                ),
              ),
            ),
          ),
        );

        final flowBox = tester.renderObject<RenderBox>(
          find.byType(SettingsColumnFlow),
        );
        expect(flowBox.size, const Size(280, 60 + 16 + 90 + 16 + 50));
        expect(tester.getTopLeft(find.byKey(key1)), const Offset(0, 0));
        expect(tester.getTopLeft(find.byKey(key2)), const Offset(0, 76));
        expect(tester.getTopLeft(find.byKey(key3)), const Offset(0, 182));
        expect(tester.getSize(find.byKey(key2)), const Size(280, 90));
      },
    );

    testWidgets(
      'places oversized child taller than availableHeight without errors',
      (tester) async {
        const key1 = Key('normal');
        const key2 = Key('oversized');
        const key3 = Key('after');

        await tester.pumpWidget(
          const Directionality(
            textDirection: TextDirection.ltr,
            child: Align(
              alignment: Alignment.topLeft,
              child: SettingsColumnFlow(
                columnWidth: 180,
                availableHeight: 150,
                itemSpacing: 20,
                columnSpacing: 24,
                children: [
                  SizedBox(key: key1, height: 60),
                  SizedBox(key: key2, height: 300),
                  SizedBox(key: key3, height: 50),
                ],
              ),
            ),
          ),
        );

        final flowBox = tester.renderObject<RenderBox>(
          find.byType(SettingsColumnFlow),
        );
        // Column 1: normal (0..60)
        // Column 2: oversized (0..300)
        // Column 3: after (0..50)
        expect(flowBox.size, const Size(180 * 3 + 24 * 2, 300));
        expect(tester.getTopLeft(find.byKey(key1)), const Offset(0, 0));
        expect(tester.getTopLeft(find.byKey(key2)), const Offset(204, 0));
        expect(tester.getTopLeft(find.byKey(key3)), const Offset(408, 0));
      },
    );

    testWidgets(
      'starts a new column when SettingsFlowItem has forceNewColumn true',
      (tester) async {
        const key1 = Key('col1-a');
        const key2 = Key('col2-forced');
        const key3 = Key('col2-b');

        await tester.pumpWidget(
          const Directionality(
            textDirection: TextDirection.ltr,
            child: Align(
              alignment: Alignment.topLeft,
              child: SettingsColumnFlow(
                columnWidth: 200,
                availableHeight: 500,
                itemSpacing: 20,
                columnSpacing: 30,
                children: [
                  SizedBox(key: key1, height: 80),
                  SettingsFlowItem(
                    forceNewColumn: true,
                    child: SizedBox(key: key2, height: 90),
                  ),
                  SizedBox(key: key3, height: 70),
                ],
              ),
            ),
          ),
        );

        final flowBox = tester.renderObject<RenderBox>(
          find.byType(SettingsColumnFlow),
        );
        expect(flowBox.size, const Size(200 + 30 + 200, 90 + 20 + 70));
        expect(tester.getTopLeft(find.byKey(key1)), const Offset(0, 0));
        expect(tester.getTopLeft(find.byKey(key2)), const Offset(230, 0));
        expect(tester.getTopLeft(find.byKey(key3)), const Offset(230, 110));
      },
    );
  });

  group('SettingsScrollView responsive layouts', () {
    const longSubtitle =
        'This is an intentionally long settings description that should wrap '
        'cleanly across multiple lines without overflowing on narrow zune, '
        'phone, or desktop viewports.';

    Widget buildSampleSettingsPage() {
      return SettingsScrollView(
        children: [
          SettingsGroup(
            title: 'Playback',
            children: [
              SettingsBoxToggle(
                title: 'Adaptive Switching',
                subtitle: longSubtitle,
                value: true,
                onChanged: (_) {},
              ),
              SettingsBoxComboBox<String>(
                title: 'Queue Mode',
                subtitle: longSubtitle,
                value: 'next',
                items: const [
                  SettingsBoxComboBoxItem(value: 'next', title: 'Play Next'),
                  SettingsBoxComboBoxItem(value: 'end', title: 'Add to End'),
                ],
                onChanged: (_) {},
              ),
              SettingsActionBlock(
                title: 'Reset Cache',
                subtitle: longSubtitle,
                buttonLabel: 'Clear cache',
                onPressed: () {},
              ),
            ],
          ),
          SettingsGroup(
            title: 'Appearance',
            children: [
              SettingsBoxToggle(
                title: 'Dynamic Colors',
                subtitle: longSubtitle,
                value: false,
                onChanged: (_) {},
              ),
            ],
          ),
        ],
      );
    }

    testWidgets('uses vertical layout on zune (300x600) with wrapping text', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(300, 600);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(_buildResponsiveApp(buildSampleSettingsPage()));
      await tester.pump(const Duration(seconds: 2));

      expect(tester.takeException(), isNull);
      expect(find.byType(SmoothHorizontalScroll), findsNothing);
      final scrollView = tester.widget<SingleChildScrollView>(
        find.byType(SingleChildScrollView),
      );
      expect(scrollView.scrollDirection, Axis.vertical);

      final subtitleWidget = tester.widget<Text>(
        find.text(longSubtitle).first,
      );
      expect(subtitleWidget.softWrap, isTrue);
      expect(subtitleWidget.overflow, isNull);
    });

    testWidgets('uses compact horizontal layout on phone (390x600)', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(390, 600);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(_buildResponsiveApp(buildSampleSettingsPage()));
      await tester.pump(const Duration(seconds: 2));

      expect(tester.takeException(), isNull);
      expect(find.byType(SmoothHorizontalScroll), findsOneWidget);
      final scrollView = tester.widget<SingleChildScrollView>(
        find.byType(SingleChildScrollView),
      );
      expect(scrollView.scrollDirection, Axis.horizontal);

      final flow = tester.widget<SettingsColumnFlow>(
        find.byType(SettingsColumnFlow).first,
      );
      expect(flow.columnWidth, closeTo(294.0, 0.01));
    });

    testWidgets('uses standard 320px horizontal layout on desktop (1280x800)', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(1280, 800);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      await tester.pumpWidget(_buildResponsiveApp(buildSampleSettingsPage()));
      await tester.pump(const Duration(seconds: 2));

      expect(tester.takeException(), isNull);
      expect(find.byType(SmoothHorizontalScroll), findsOneWidget);
      final flow = tester.widget<SettingsColumnFlow>(
        find.byType(SettingsColumnFlow).first,
      );
      expect(flow.columnWidth, 320.0);
    });

    testWidgets(
      'renders short and long Latin and CJK vertical watermarks without overflow',
      (tester) async {
        final errors = <FlutterErrorDetails>[];
        final previousOnError = FlutterError.onError;
        FlutterError.onError = (details) {
          errors.add(details);
          previousOnError?.call(details);
        };
        addTearDown(() => FlutterError.onError = previousOnError);

        tester.view.physicalSize = const Size(1280, 520);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        const shortCjkTitle = '\u672C\u6A5F';
        const longCjkTitle =
            '\u305D\u306E\u4ED6\u306E\u88C5\u7F6E\u3068\u8A2D\u5B9A\u9805\u76EE\u306E\u7BA1\u7406';

        await tester.pumpWidget(
          _buildResponsiveApp(
            SettingsScrollView(
              children: [
                SettingsGroup(
                  title: 'Theme',
                  children: [
                    SettingsBoxToggle(
                      title: 'Dynamic Colors',
                      subtitle: longSubtitle,
                      value: true,
                      onChanged: (_) {},
                    ),
                  ],
                ),
                SettingsGroup(
                  title: 'This Device and Other Connected Devices',
                  children: [
                    SettingsBoxToggle(
                      title: 'Allow Sync',
                      subtitle: longSubtitle,
                      value: false,
                      onChanged: (_) {},
                    ),
                  ],
                ),
                SettingsGroup(
                  title: shortCjkTitle,
                  children: [
                    SettingsBoxToggle(
                      title: 'Local Playback',
                      subtitle: longSubtitle,
                      value: true,
                      onChanged: (_) {},
                    ),
                  ],
                ),
                SettingsGroup(
                  title: longCjkTitle,
                  children: [
                    SettingsBoxToggle(
                      title: 'Remote Control',
                      subtitle: longSubtitle,
                      value: true,
                      onChanged: (_) {},
                    ),
                  ],
                ),
              ],
            ),
          ),
        );
        await tester.pump(const Duration(seconds: 2));

        expect(tester.takeException(), isNull);
        expect(errors, isEmpty);

        // Latin groups use RotatedBox(quarterTurns: 1) with uppercase text.
        expect(find.byType(RotatedBox), findsNWidgets(2));
        expect(find.text('THEME'), findsOneWidget);
        expect(
          find.text('THIS DEVICE AND OTHER CONNECTED DEVICES'),
          findsOneWidget,
        );

        // CJK groups use vertical RTL Wrap for character columns.
        expect(find.byType(Wrap), findsNWidgets(2));
        final wraps = tester.widgetList<Wrap>(find.byType(Wrap)).toList();
        for (final wrap in wraps) {
          expect(wrap.direction, Axis.vertical);
          expect(wrap.textDirection, TextDirection.rtl);
        }

        // Foreground SettingsColumnFlow gently overlaps the watermark's right
        // edge by 12px on desktop (~20% of the 56px watermark width).
        final firstGroupFlow = find.byType(SettingsColumnFlow).first;
        final firstWatermark = find.byType(RotatedBox).first;
        final flowRect = tester.getRect(firstGroupFlow);
        final watermarkRect = tester.getRect(firstWatermark);
        expect(flowRect.top, closeTo(watermarkRect.top, 0.01));
        expect(flowRect.left, closeTo(watermarkRect.right - 12.0, 0.01));
      },
    );
  });
}
