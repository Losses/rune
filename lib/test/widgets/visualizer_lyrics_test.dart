import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_lyrics.dart';

List<LyricContentLine> _lines(String text, {int end = 5000}) => [
  LyricContentLine(
    startTime: 0,
    endTime: end,
    sections: [
      LyricContentLineSection(startTime: 0, endTime: end, content: text),
    ],
  ),
];

void main() {
  test('City Craft draws lyrics that have times', () {
    expect(sceneDrawsLyrics(kCityCraftScenePath, _lines('1')), isTrue);
    expect(sceneDrawsLyrics(kCityCraftScenePath, _lines('1', end: 0)), isFalse);
    expect(sceneDrawsLyrics(kCityCraftScenePath, const []), isFalse);
    expect(sceneDrawsLyrics('builtin:Armillary', _lines('1')), isFalse);
    expect(sceneDrawsLyrics(null, _lines('1')), isFalse);
  });

  testWidgets('sends the lyrics while City Craft is on screen', (tester) async {
    final page = _Page(tester);
    await page.show(_lines('1'));
    expect(page.sent, isEmpty);

    page.controller.scenePath.value = kCityCraftScenePath;
    expect(page.sent, ['1']);
    await page.show(_lines('2'));
    expect(page.sent, ['1', '2']);
    page.controller.scenePath.value = 'builtin:Armillary';
    expect(page.sent, ['1', '2', '']);
  });

  testWidgets('takes them away while there are none, and once', (tester) async {
    final page = _Page(tester);
    page.controller.scenePath.value = kCityCraftScenePath;
    await page.show(const []);
    expect(page.sent, isEmpty);
    final lines = _lines('1');
    await page.show(lines);
    await page.show(lines);
    await page.show(const []);
    await page.show(_lines('no times', end: 0));
    expect(page.sent, ['1', '']);
  });

  testWidgets('follows the setting', (tester) async {
    final page = _Page(tester);
    page.controller.scenePath.value = kCityCraftScenePath;
    await page.show(_lines('1'));
    page.scenes.setCityLyrics(CityLyrics.standing);
    expect(page.sent, ['1', '1 standing']);
  });

  testWidgets('takes them away under another page and when it goes', (
    tester,
  ) async {
    final page = _Page(tester);
    final lines = _lines('1');
    page.controller.scenePath.value = kCityCraftScenePath;
    await page.show(lines);
    await page.show(lines, covered: true);
    expect(page.sent, ['1', '']);
    await page.show(lines);
    expect(page.sent, ['1', '', '1']);
    await tester.pumpWidget(const SizedBox());
    expect(page.sent, ['1', '', '1', '']);
  });
}

class _Page {
  _Page(this.tester) {
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      controller.dispose();
      scenes.dispose();
    });
  }

  final WidgetTester tester;
  final controller = VisualizerController();
  final scenes = _Scenes();
  final sent = <String>[];

  Future<void> show(List<LyricContentLine> lyrics, {bool covered = false}) =>
      tester.pumpWidget(
        ChangeNotifierProvider<VisualizerScenesProvider>.value(
          value: scenes,
          child: TickerMode(
            enabled: !covered,
            child: VisualizerLyrics(
              controller: controller,
              lyrics: lyrics,
              send: (request) => sent.add(
                [
                  for (final line in request.lines)
                    line.sections.single.content,
                  if (request.standing && request.lines.isNotEmpty) 'standing',
                ].join(' '),
              ),
            ),
          ),
        ),
      );
}

class _Scenes extends ChangeNotifier implements VisualizerScenesProvider {
  @override
  CityLyrics cityLyrics = CityLyrics.projected;

  @override
  void setCityLyrics(CityLyrics value) {
    cityLyrics = value;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
