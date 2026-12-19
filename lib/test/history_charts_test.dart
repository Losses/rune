import 'dart:ui' show PointerDeviceKind, SemanticsAction;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';
import '../screens/history/details/history_skip_positions.dart';
import '../screens/history/widgets/history_charts.dart';
import '../screens/history/widgets/history_metro.dart';
import '../screens/history/widgets/history_raw_widgets.dart';
import '../widgets/ax_pressure.dart';

Widget _app(Widget child, {bool reduce = false, double scale = 1}) => FluentApp(
  localizationsDelegates: AppLocalizations.localizationsDelegates,
  supportedLocales: AppLocalizations.supportedLocales,
  home: Builder(
    builder: (context) => MediaQuery(
      data: MediaQuery.of(context).copyWith(
        disableAnimations: reduce,
        textScaler: TextScaler.linear(scale),
      ),
      child: Center(child: SizedBox(width: 320, child: child)),
    ),
  ),
);

Future<void> _key(WidgetTester tester, LogicalKeyboardKey key) async {
  await tester.sendKeyEvent(key);
  await tester.pump();
}

void main() {
  testWidgets(
    'a single heading supports talkback, keyboard and button semantics',
    (tester) async {
      var presses = 0;
      await tester.pumpWidget(
        _app(
          HistoryAction(
            label: 'Open calendar',
            header: true,
            onPressed: () => presses++,
            child: const Text('visible text'),
          ),
          reduce: true,
        ),
      );
      final header = tester.getSemantics(
        find.bySemanticsLabel('Open calendar'),
      );
      expect(header.flagsCollection.isHeader, isTrue);
      expect(header.flagsCollection.isButton, isTrue);
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      expect(find.bySemanticsLabel('visible text'), findsNothing);
      tester.semantics.tap(find.semantics.byLabel('Open calendar'));
      await _key(tester, LogicalKeyboardKey.tab);
      await _key(tester, LogicalKeyboardKey.enter);
      await _key(tester, LogicalKeyboardKey.space);
      expect(presses, 3);
      expect(find.byType(AxPressure), findsNothing);
    },
  );

  testWidgets('touch can inspect and scrub values without changing scope', (
    tester,
  ) async {
    int? selected;
    await tester.pumpWidget(
      _app(
        HistoryColumns(
          label: 'Plays',
          items: const [
            (label: 'Jan', description: 'January, 6 plays', value: 6.0),
            (label: 'Feb', description: 'February, 9 plays', value: 9.0),
          ],
          onSelected: (i) => selected = i,
        ),
      ),
    );
    final rect = tester.getRect(find.byType(HistoryPlot));
    final touch = await tester.startGesture(
      rect.centerLeft + const Offset(50, 0),
    );
    await tester.pump(const Duration(milliseconds: 600));
    expect(find.text('January, 6 plays'), findsNothing);
    expect(find.semantics.byValue('January, 6 plays').evaluate(), hasLength(1));
    await touch.moveTo(rect.centerRight - const Offset(50, 0));
    await tester.pump();
    expect(find.text('February, 9 plays'), findsNothing);
    expect(
      find.semantics.byValue('February, 9 plays').evaluate(),
      hasLength(1),
    );
    await touch.up();
    await tester.pump();
    expect(find.text('February, 9 plays'), findsNothing);
    expect(selected, isNull);
    await tester.tapAt(rect.centerLeft + const Offset(50, 0));
    expect(selected, 0);
    await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
  });

  testWidgets('adjustable columns expose every value and stop at boundaries', (
    tester,
  ) async {
    int? selected;
    await tester.pumpWidget(
      _app(
        HistoryColumns(
          label: 'Plays',
          items: const [
            (label: 'Jan', description: 'January, 6 plays', value: 6.0),
            (label: 'Feb', description: 'February, 9 plays', value: 9.0),
            (label: 'Mar', description: 'March, 0 plays', value: 0.0),
          ],
          previous: const [2, 3, 4],
          average: 5,
          onSelected: (i) => selected = i,
        ),
      ),
    );
    final middle = find.semantics.byValue('February, 9 plays');
    expect(
      middle.evaluate().single.getSemanticsData().hasAction(
        SemanticsAction.increase,
      ),
      isTrue,
    );
    tester.semantics.increase(middle);
    await tester.pump();
    final end = find.semantics.byValue('March, 0 plays');
    expect(
      end.evaluate().single.getSemanticsData().hasAction(
        SemanticsAction.increase,
      ),
      isFalse,
    );
    tester.semantics.decrease(end);
    await tester.pump();
    tester.semantics.tap(middle);
    expect(selected, 1);
    await _key(tester, LogicalKeyboardKey.tab);
    await _key(tester, LogicalKeyboardKey.home);
    await _key(tester, LogicalKeyboardKey.space);
    expect(selected, 0);
    await _key(tester, LogicalKeyboardKey.end);
    await _key(tester, LogicalKeyboardKey.enter);
    expect(selected, 2);
  });

  testWidgets(
    'leap month arrow navigation, last-day hit testing and speech agree',
    (tester) async {
      String? selected;
      await tester.pumpWidget(
        _app(
          HistoryMonthGrid(
            month: DateTime.utc(2024, 2),
            days: const [
              HistoryCalendarDayCell(
                localDate: '2024-02-22',
                plays: 7,
                listenedMs: 127000,
                quantile: 4,
              ),
            ],
            onSelected: (v) => selected = v,
          ),
        ),
      );
      expect(
        find.semantics.byValue(RegExp('Feb 22.*7 plays')).evaluate(),
        hasLength(1),
      );
      await _key(tester, LogicalKeyboardKey.tab);
      await _key(tester, LogicalKeyboardKey.arrowDown);
      await _key(tester, LogicalKeyboardKey.enter);
      expect(selected, '2024-02-29');
      await _key(tester, LogicalKeyboardKey.home);
      await _key(tester, LogicalKeyboardKey.enter);
      expect(selected, '2024-02-01');
      final gesture = find
          .descendant(
            of: find.byType(HistoryMonthGrid),
            matching: find.byType(GestureDetector),
          )
          .last;
      final rect = tester.getRect(gesture);
      await tester.tapAt(
        rect.topLeft + Offset(rect.width / 2, rect.height * 5.5 / 7),
      );
      await tester.pump();
      expect(selected, '2024-02-29');
    },
  );

  for (final scale in [1.0, 2.0]) {
    testWidgets(
      'expanded calendar keeps its readout above every day at $scale×',
      (tester) async {
        String? selected;
        await tester.pumpWidget(
          _app(
            HistoryMonthGrid(
              month: DateTime.utc(2026, 3),
              showReadout: true,
              days: const [
                HistoryCalendarDayCell(
                  localDate: '2026-03-01',
                  plays: 527,
                  listenedMs: 61440000,
                  quantile: 4,
                ),
              ],
              onSelected: (day) => selected = day,
            ),
            scale: scale,
          ),
        );
        final plot = find.byType(HistoryPlot);
        final gesture = find.descendant(
          of: plot,
          matching: find.byType(GestureDetector),
        );
        final box = tester.getRect(gesture);
        void check(String pattern) {
          final value = RegExp(pattern);
          expect(find.semantics.byValue(value).evaluate(), hasLength(1));
          final label = tester.getRect(find.textContaining(value));
          expect(label.bottom, lessThan(box.top));
          expect(tester.getRect(gesture), box);
        }

        check('Mar 1,.*527 plays');
        await _key(tester, LogicalKeyboardKey.tab);
        await _key(tester, LogicalKeyboardKey.end);
        check('Mar 31,.*0 plays');
        await _key(tester, LogicalKeyboardKey.enter);
        expect(selected, '2026-03-31');
        final pitch = box.width / 7;
        final finger = await tester.startGesture(
          box.bottomRight - Offset(.5 * pitch, 5.5 * pitch),
        );
        await tester.pump(const Duration(milliseconds: 600));
        check('Mar 1,.*527 plays');
        await finger.moveTo(box.bottomLeft + Offset(1.5 * pitch, -.5 * pitch));
        await tester.pump();
        check('Mar 31,.*0 plays');
        await finger.up();
        await tester.pump();
        expect(selected, '2026-03-31');
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'short monthly charts hit the painted day even on the final row',
    (tester) async {
      String? chosen;
      await tester.pumpWidget(
        _app(
          HistoryMonthGrid(
            month: DateTime.utc(2026, 3),
            maxGridHeight: 120,
            showTitle: false,
            days: const [],
            onSelected: (day) => chosen = day,
          ),
        ),
      );
      final plot = find.byType(HistoryPlot);
      final box = tester.getRect(plot);
      expect(box.height, 120);
      // March starts on a Sunday. The first six cells have no date.
      await tester.tapAt(box.topLeft + const Offset(14, 10));
      expect(chosen, isNull);
      await tester.tapAt(box.topLeft + Offset(box.width * 6.5 / 7, 10));
      expect(chosen, '2026-03-01');
      await tester.tapAt(box.topLeft + Offset(box.width * 1.5 / 7, 110));
      expect(chosen, '2026-03-31');
      await _key(tester, LogicalKeyboardKey.tab);
      await _key(tester, LogicalKeyboardKey.end);
      expect(
        find.semantics.byValue(RegExp('Mar 31.*0 plays')).evaluate(),
        hasLength(1),
      );
    },
  );

  testWidgets('clock gestures use the same hour indices as the keyboard', (
    tester,
  ) async {
    int? selected;
    await tester.pumpWidget(
      _app(
        HistoryHourDial(
          hourlyPlays: List.filled(24, 1),
          onSelected: (value) => selected = value,
        ),
      ),
    );
    final center = tester.getCenter(find.byType(HistoryHourDial));
    await tester.tapAt(center + const Offset(87, 10));
    expect(selected, 6);
    await _key(tester, LogicalKeyboardKey.tab);
    await _key(tester, LogicalKeyboardKey.end);
    await _key(tester, LogicalKeyboardKey.space);
    expect(selected, 23);
  });

  testWidgets(
    'skip band uses fractional boundaries, known durations and bounded gestures',
    (tester) async {
      var opened = 0;
      await tester.pumpWidget(
        _app(
          HistorySkipPositions(
            skipBand: [2, ...List.filled(38, 0), 1],
            skipped: 4,
            onOpen: () => opened++,
          ),
        ),
      );
      final chart = find.byType(HistoryPlot);
      final plot = tester.widget<HistoryPlot>(chart);
      expect(plot.count, 40);
      expect(tester.getSize(chart).height, 64);
      expect(
        find.text('3 of 4 skips have a known track duration.'),
        findsOneWidget,
      );
      const first = '0% to 2.5% of the song, 2 skips, 67% of measured skips';
      const second = '2.5% to 5% of the song, 0 skips, 0% of measured skips';
      const last = '97.5% to 100% of the song, 1 skip, 33% of measured skips';
      expect(plot.describe(0), first);
      expect(plot.describe(39), last);
      await _key(tester, LogicalKeyboardKey.tab);
      final start = find.semantics.byValue(first);
      expect(start.evaluate(), hasLength(1));
      expect(
        start.evaluate().single.getSemanticsData().hasAction(
          SemanticsAction.decrease,
        ),
        isFalse,
      );
      tester.semantics.increase(start);
      await tester.pump();
      expect(find.text(second), findsOneWidget);
      await _key(tester, LogicalKeyboardKey.end);
      await _key(tester, LogicalKeyboardKey.arrowRight);
      final end = find.semantics.byValue(last);
      expect(
        end.evaluate().single.getSemanticsData().hasAction(
          SemanticsAction.increase,
        ),
        isFalse,
      );
      tester.semantics.tap(end);
      await _key(tester, LogicalKeyboardKey.home);
      expect(find.text(first), findsOneWidget);
      await _key(tester, LogicalKeyboardKey.space);
      await _key(tester, LogicalKeyboardKey.enter);
      expect(opened, 3);
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('readers and keyboards can pin a skip value without losing it', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(
        HistorySkipPositions(
          skipBand: [1, 2, ...List.filled(38, 0)],
          skipped: 3,
        ),
      ),
    );
    final plot = tester.widget<HistoryPlot>(find.byType(HistoryPlot));
    final peak = plot.describe(1);
    final next = plot.describe(2);
    expect(find.text(peak), findsNothing);
    tester.semantics.tap(find.semantics.byValue(peak));
    await tester.pump();
    expect(find.text(peak), findsOneWidget);
    tester.semantics.increase(find.semantics.byValue(peak));
    await tester.pump();
    expect(find.text(next), findsOneWidget);
    tester.semantics.tap(find.semantics.byValue(next));
    await tester.pump();
    expect(find.text(next), findsNothing);
    tester.semantics.increase(find.semantics.byValue(next));
    await tester.pump();
    expect(find.text(plot.describe(3)), findsOneWidget);
    await _key(tester, LogicalKeyboardKey.tab);
    await _key(tester, LogicalKeyboardKey.end);
    final last = find.text(plot.describe(39));
    expect(last, findsOneWidget);
    await _key(tester, LogicalKeyboardKey.enter);
    expect(last, findsNothing);
    await _key(tester, LogicalKeyboardKey.space);
    expect(last, findsOneWidget);
    await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
  });

  testWidgets('skip band preserves all forty hit positions on narrow screens', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(
        Align(
          child: SizedBox(
            width: 88,
            child: SingleChildScrollView(
              child: HistorySkipPositions(
                skipBand: List.filled(40, 1),
                skipped: 40,
              ),
            ),
          ),
        ),
        scale: 2,
      ),
    );
    final chart = find.byType(HistoryPlot);
    final plot = tester.widget<HistoryPlot>(chart);
    final rect = tester.getRect(chart);
    for (var i = 0; i < 40; i++) {
      expect(
        plot.hitTest(Offset((i + .5) * rect.width / 40, 10), rect.size),
        i,
      );
    }
    expect(plot.hitTest(Offset.zero, rect.size), 0);
    expect(plot.hitTest(Offset(rect.width, 0), rect.size), 39);
    expect(plot.hitTest(const Offset(-.1, 0), rect.size), isNull);
    await tester.tapAt(rect.topRight + const Offset(-1, 10));
    await tester.pump();
    final text = find.text(plot.describe(39));
    expect(tester.widget<Text>(text).maxLines, isNull);
    expect(tester.getSize(text).width, lessThanOrEqualTo(88));
    expect(tester.takeException(), isNull);
  });

  testWidgets('skip readouts scroll into view after explicit selection', (
    tester,
  ) async {
    final scroll = ScrollController();
    addTearDown(scroll.dispose);
    await tester.pumpWidget(
      _app(
        SizedBox(
          height: 200,
          child: SingleChildScrollView(
            controller: scroll,
            child: Column(
              children: [
                const SizedBox(height: 124),
                HistorySkipPositions(skipBand: List.filled(40, 1), skipped: 40),
              ],
            ),
          ),
        ),
      ),
    );
    final chart = find.byType(HistoryPlot);
    final rect = tester.getRect(chart);
    final point = rect.topLeft + const Offset(3, 20);
    final hold = await tester.startGesture(point);
    await tester.pump(const Duration(milliseconds: 650));
    expect(scroll.offset, 0);
    await hold.up();
    await tester.pumpAndSettle();
    await tester.tapAt(point);
    await tester.pumpAndSettle();
    final readout = find.text(tester.widget<HistoryPlot>(chart).describe(0));
    expect(scroll.offset, greaterThan(0));
    expect(
      tester.getBottomLeft(readout).dy,
      lessThanOrEqualTo(
        tester.getBottomLeft(find.byType(SingleChildScrollView)).dy + .1,
      ),
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'skip tiles preserve the five intensity thresholds and two-pixel gaps',
    (tester) async {
      await tester.pumpWidget(
        _app(
          FluentTheme(
            data: FluentThemeData(brightness: Brightness.dark),
            child: HistorySkipPositions(
              skipBand: [0, 2, 3, 9, 15, 20, ...List.filled(34, 0)],
              skipped: 49,
            ),
          ),
        ),
      );
      final chart = find.byType(HistoryPlot);
      final painter = tester.widget<HistoryPlot>(chart).painter(null);
      final metro = HistoryMetro.of(tester.element(chart));
      final ink = metro.ink;
      final accent = metro.accent;
      expect(
        (Canvas canvas) => painter.paint(canvas, const Size(398, 64)),
        paints
          ..rect(
            rect: const Rect.fromLTWH(0, 0, 8, 44),
            color: ink.withValues(alpha: .12),
          )
          ..rect(
            rect: const Rect.fromLTWH(10, 0, 8, 44),
            color: ink.withValues(alpha: .22),
          )
          ..rect(
            rect: const Rect.fromLTWH(20, 0, 8, 44),
            color: ink.withValues(alpha: .38),
          )
          ..rect(
            rect: const Rect.fromLTWH(30, 0, 8, 44),
            color: ink.withValues(alpha: .58),
          )
          ..rect(rect: const Rect.fromLTWH(40, 0, 8, 44), color: accent)
          ..rect(rect: const Rect.fromLTWH(50, 0, 8, 44), color: accent),
      );
    },
  );

  testWidgets(
    'skip positions distinguish missing track lengths from no skips',
    (tester) async {
      for (final bins in [<int>[], List.filled(40, 0)]) {
        await tester.pumpWidget(
          _app(HistorySkipPositions(skipBand: bins, skipped: 4)),
        );
        expect(find.byType(HistoryPlot), findsNothing);
        expect(find.text('No skips in this period'), findsNothing);
        expect(
          find.text('Skip positions are unavailable without track durations.'),
          findsOneWidget,
        );
      }
      await tester.pumpWidget(
        _app(const HistorySkipPositions(skipBand: [], skipped: 0)),
      );
      expect(find.text('No skips in this period'), findsOneWidget);
    },
  );

  testWidgets('median and the open-ended skip bin are announced exactly', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(
        HistorySkipDial(
          skipRoute: [...List.filled(35, 0), 4],
          medianSkipMs: 231000,
        ),
      ),
    );
    expect(
      find.semantics
          .byValue(RegExp(r'2:55\+.*4 skipped.*3 minutes 51 seconds'))
          .evaluate(),
      hasLength(1),
    );
    await tester.pumpWidget(
      _app(const HistorySkipDial(skipRoute: [], medianSkipMs: 0)),
    );
    expect(find.text('No skips in this period'), findsOneWidget);
  });

  testWidgets('reduced motion reveals content on the first frame', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(const HistoryEntrance(index: 5, child: Text('ready')), reduce: true),
    );
    expect(
      find.descendant(
        of: find.byType(HistoryEntrance),
        matching: find.byType(Opacity),
      ),
      findsNothing,
    );
    await tester.pumpWidget(
      _app(const HistoryEntrance(index: 5, child: Text('ready'))),
    );
    final opacity = find.descendant(
      of: find.byType(HistoryEntrance),
      matching: find.byType(Opacity),
    );
    expect(tester.widget<Opacity>(opacity).opacity, 0);
    await tester.pumpAndSettle();
    expect(tester.widget<Opacity>(opacity).opacity, 1);
  });

  testWidgets(
    'month grid updates plot cursor on selection and preserves it across peak refreshes',
    (tester) async {
      String selected = '2026-03-01';
      List<HistoryCalendarDayCell> days = const [
        HistoryCalendarDayCell(
          localDate: '2026-03-01',
          plays: 5,
          listenedMs: 60000,
          quantile: 4,
        ),
        HistoryCalendarDayCell(
          localDate: '2026-03-10',
          plays: 2,
          listenedMs: 30000,
          quantile: 2,
        ),
        HistoryCalendarDayCell(
          localDate: '2026-03-20',
          plays: 1,
          listenedMs: 15000,
          quantile: 1,
        ),
      ];
      late StateSetter rebuild;
      await tester.pumpWidget(
        _app(
          StatefulBuilder(
            builder: (context, setState) {
              rebuild = setState;
              return HistoryMonthGrid(
                month: DateTime.utc(2026, 3),
                maxGridHeight: 160,
                showTitle: false,
                showReadout: true,
                selected: selected,
                days: days,
                onSelected: (day) => setState(() => selected = day),
              );
            },
          ),
        ),
      );
      expect(find.textContaining('Mar 1'), findsOneWidget);
      // Move keyboard cursor to day 20 without changing selected date.
      await _key(tester, LogicalKeyboardKey.tab);
      for (var i = 0; i < 19; i++) {
        await _key(tester, LogicalKeyboardKey.arrowRight);
      }
      expect(find.textContaining('Mar 20'), findsOneWidget);
      // Refresh play counts/peaks while selected stays unchanged: cursor stays on Mar 20.
      rebuild(() {
        days = const [
          HistoryCalendarDayCell(
            localDate: '2026-03-01',
            plays: 1,
            listenedMs: 10000,
            quantile: 1,
          ),
          HistoryCalendarDayCell(
            localDate: '2026-03-10',
            plays: 9,
            listenedMs: 90000,
            quantile: 4,
          ),
          HistoryCalendarDayCell(
            localDate: '2026-03-20',
            plays: 4,
            listenedMs: 40000,
            quantile: 2,
          ),
        ];
      });
      await tester.pump();
      expect(find.textContaining('Mar 20'), findsOneWidget);
      // Explicit selection change updates the cursor to the newly selected day.
      rebuild(() => selected = '2026-03-10');
      await tester.pump();
      expect(find.textContaining('Mar 10'), findsOneWidget);
    },
  );

  testWidgets('clock dial syncs highlight when selected hour changes externally', (
    tester,
  ) async {
    int selected = 6;
    late StateSetter rebuild;
    await tester.pumpWidget(
      _app(
        StatefulBuilder(
          builder: (context, setState) {
            rebuild = setState;
            return HistoryHourDial(
              hourlyPlays: List.filled(24, 1),
              selected: selected,
              onSelected: (value) => setState(() => selected = value),
            );
          },
        ),
      ),
    );
    final center = tester.getCenter(find.byType(HistoryHourDial));
    await tester.tapAt(center + const Offset(87, 10));
    await tester.pump();
    expect(selected, 6);
    expect(tester.widget<HistoryPlot>(find.byType(HistoryPlot)).selected, 6);
    rebuild(() => selected = 7);
    await tester.pump();
    expect(tester.widget<HistoryPlot>(find.byType(HistoryPlot)).selected, 7);
    expect(find.semantics.byValue(RegExp(r'^0?7:00')).evaluate(), hasLength(1));
  });

  testWidgets('read-only unfocused plot aligns tap hint with pin and hide toggle', (
    tester,
  ) async {
    await tester.pumpWidget(
      _app(
        SizedBox(
          width: 200,
          child: HistoryColumns(
            label: 'Sample plot',
            height: 80,
            items: const [
              (label: 'A', description: 'Item 0', value: 10),
              (label: 'B', description: 'Item 1', value: 20),
            ],
          ),
        ),
      ),
    );
    final plot = find.byType(HistoryPlot);
    String? hint() => tester
        .widget<Semantics>(
          find
              .descendant(
                of: plot,
                matching: find.byWidgetPredicate(
                  (w) =>
                      w is Semantics &&
                      w.properties.hintOverrides?.onTapHint != null,
                ),
              )
              .first,
        )
        .properties
        .hintOverrides
        ?.onTapHint;
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    await mouse.moveTo(tester.getTopLeft(plot) + const Offset(150, 40));
    await tester.pump();
    expect(hint(), 'show the current value');
    await tester.tapAt(tester.getTopLeft(plot) + const Offset(150, 40));
    await tester.pump();
    expect(hint(), 'hide the current value');
    await tester.tapAt(tester.getTopLeft(plot) + const Offset(150, 40));
    await tester.pump();
    expect(hint(), 'show the current value');
  });
}
