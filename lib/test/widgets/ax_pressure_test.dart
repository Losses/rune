import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/ax_pressure.dart';
import 'package:rune/widgets/ax_reveal/ax_reveal.dart';
import 'package:rune/widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'package:rune/widgets/start_screen/link_tile.dart';
import 'package:rune/widgets/tile/tile.dart';

void main() {
  testWidgets('pan zoom uses the local origin and displacement', (
    tester,
  ) async {
    await tester.pumpWidget(
      const FluentApp(
        home: Align(
          alignment: Alignment.topLeft,
          child: Padding(
            padding: EdgeInsets.only(left: 100, top: 80),
            child: SizedBox(
              width: 100,
              height: 100,
              child: AxPressure(child: SizedBox.expand()),
            ),
          ),
        ),
      ),
    );
    final listener = tester.widget<Listener>(
      find
          .descendant(
            of: find.byType(AxPressure),
            matching: find.byType(Listener),
          )
          .first,
    );
    listener.onPointerPanZoomUpdate!(
      const PointerPanZoomUpdateEvent(
        position: Offset(50, 50),
        pan: Offset(10, 0),
      ),
    );
    await tester.pump();
    final transform = tester.widget<Transform>(
      find
          .descendant(
            of: find.byType(AxPressure),
            matching: find.byType(Transform),
          )
          .first,
    );
    // A point just right of center tilts around Y; global widget origin is irrelevant.
    expect(transform.transform.entry(0, 2).abs(), lessThan(0.1));
    expect(transform.transform.entry(0, 2).abs(), greaterThan(0.001));
  });
  testWidgets('changing viewport metrics cancels an active tilt', (
    tester,
  ) async {
    Widget build(double ratio) => MediaQuery(
      data: MediaQueryData(size: const Size(800, 600), devicePixelRatio: ratio),
      child: const Directionality(
        textDirection: TextDirection.ltr,
        child: Align(
          alignment: Alignment.topLeft,
          child: SizedBox(
            width: 100,
            height: 100,
            child: AxPressure(child: SizedBox.expand()),
          ),
        ),
      ),
    );
    await tester.pumpWidget(build(1));
    Listener listener() => tester.widget<Listener>(
      find
          .descendant(
            of: find.byType(AxPressure),
            matching: find.byType(Listener),
          )
          .first,
    );
    Matrix4 transform() => tester
        .widget<Transform>(
          find
              .descendant(
                of: find.byType(AxPressure),
                matching: find.byType(Transform),
              )
              .first,
        )
        .transform;
    expect(transform(), Matrix4.identity());
    listener().onPointerDown!(const PointerDownEvent(position: Offset(80, 50)));
    await tester.pump();
    expect(transform().entry(0, 2).abs(), greaterThan(0.001));
    await tester.pumpWidget(build(2));
    expect(transform(), Matrix4.identity());
    listener().onPointerMove!(const PointerMoveEvent(position: Offset(90, 50)));
    await tester.pump();
    expect(transform(), Matrix4.identity());
    listener().onPointerUp!(const PointerUpEvent(position: Offset(90, 50)));
    listener().onPointerDown!(const PointerDownEvent(position: Offset(80, 50)));
    await tester.pump();
    expect(transform().entry(0, 2).abs(), greaterThan(0.001));
  });

  testWidgets('LinkTile stays mounted and invokes onPressed on tap', (
    tester,
  ) async {
    var pressed = 0;
    await tester.pumpWidget(
      FluentApp(
        home: RevealEffectContext(
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              width: 120,
              height: 120,
              child: LinkTile(
                title: 'Settings',
                icon: FluentIcons.settings,
                onPressed: () => pressed++,
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    final tileStateBefore = tester.state<TileState>(find.byType(Tile));
    expect(
      find.descendant(
        of: find.byType(LinkTile),
        matching: find.byType(AxReveal0),
      ),
      findsOneWidget,
    );

    final gesture = await tester.startGesture(
      tester.getCenter(find.byType(LinkTile)),
    );
    await tester.pump();
    expect(
      identical(tester.state<TileState>(find.byType(Tile)), tileStateBefore),
      isTrue,
    );

    await gesture.up();
    await tester.pump();
    expect(
      identical(tester.state<TileState>(find.byType(Tile)), tileStateBefore),
      isTrue,
    );

    await tester.pump(const Duration(milliseconds: 150));
    expect(pressed, 1);
  });
}
