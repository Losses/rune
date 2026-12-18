import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/widgets/navigation_bar/parent_link.dart';

Widget _app(double textScale) => FluentApp(
  builder: (context, child) => MediaQuery(
    data: MediaQuery.of(
      context,
    ).copyWith(textScaler: TextScaler.linear(textScale)),
    child: child!,
  ),
  home: Align(
    alignment: Alignment.topLeft,
    child: ParentLink(titleFlipKey: 'title', text: 'Library', onPressed: () {}),
  ),
);

Future<double> _width(WidgetTester tester) async {
  await tester.pump();
  return tester.getSize(find.byType(ParentLink)).width;
}

void main() {
  testWidgets('a narrow scaled title cannot wrap into the links below', (
    tester,
  ) async {
    await tester.pumpWidget(
      FluentApp(
        home: MediaQuery(
          data: const MediaQueryData(textScaler: TextScaler.linear(2)),
          child: Align(
            alignment: Alignment.topLeft,
            child: SizedBox(
              width: 128,
              child: ParentLink(
                titleFlipKey: 'title',
                text: '听歌历史',
                onPressed: () {},
              ),
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final heading = find.text('听歌历史');
    expect(tester.widget<Text>(heading).maxLines, 1);
    expect(find.semantics.byLabel('听歌历史').evaluate(), hasLength(1));
    expect(tester.takeException(), isNull);
  });

  testWidgets('the title width follows the text scale', (tester) async {
    await tester.pumpWidget(_app(1));
    final plain = await _width(tester);

    await tester.pumpWidget(_app(1.3));
    final scaled = await _width(tester);

    // The width is (text width * 5) plus a fixed 12 pixels of padding.
    expect((scaled - 12) / (plain - 12), closeTo(1.3, 0.05));
  });

  testWidgets('the title width resolves the theme font family', (tester) async {
    Widget themedApp(String? fontFamily) => FluentApp(
      theme: FluentThemeData(fontFamily: fontFamily),
      home: Align(
        alignment: Alignment.topLeft,
        child: ParentLink(
          titleFlipKey: 'title',
          text: 'Tracks',
          onPressed: () {},
        ),
      ),
    );

    await tester.pumpWidget(themedApp('Ahem'));
    final width = await _width(tester);

    final painter = TextPainter(
      text: const TextSpan(
        text: 'Tracks',
        style: TextStyle(
          fontFamily: 'Ahem',
          fontSize: 17,
          fontVariations: <FontVariation>[FontVariation('wght', 400)],
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();

    expect(width, closeTo((painter.width * 5) + 12, 0.5));
  });
}
