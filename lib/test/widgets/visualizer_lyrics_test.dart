import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/visualizer_scenes.dart';
import '../../widgets/visualizer/visualizer_lyrics.dart';

List<LyricContentLine> _lines(String text, {int start = 0, int end = 5000}) => [
  LyricContentLine(
    startTime: start,
    endTime: end,
    sections: [
      LyricContentLineSection(startTime: start, endTime: end, content: text),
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

  test('City Craft draws only lyrics whose letters it has', () {
    bool draws(String text) => sceneDrawsLyrics(kCityCraftScenePath, [
      ..._lines('One'),
      ..._lines(text, start: 3000),
    ]);
    for (final text in [
      '核融合炉にさ 飛び込んでみたら ー々',
      'カタカナ ﾊﾝｶｸ 가사 歌词',
      'Ça va, garçon? Việt Nam',
      'Ёлка Ωμέγα',
      '♪ ... ♪ 123 👍',
      'Hi🎵',
      '🎵',
      '❤️',
      'Oh ❤️',
      '葛\u{E0100}飾',
      '',
    ]) {
      expect(draws(text), isTrue, reason: text);
    }
    for (final text in ['مرحبا', 'สวัสดี', 'नमस्ते', 'שלום my friend']) {
      expect(draws(text), isFalse, reason: text);
    }
    // Nor other digits than ours.
    expect(draws('١٢٣'), isFalse);
    // A separate mark would be lost.
    expect(draws('か\u3099き\u3099'), isFalse);
    expect(draws('Cafe\u0301 rendezvous'), isFalse);
    // The font has Cyrillic, but neither Љ nor љ.
    expect(draws('Љиљана'), isFalse);
  });

  test('knows the characters of the font', () {
    final font = ByteData.sublistView(
      File(
        'visualizer/src/scene/builtin_states/pixel_city/font/'
        'fusion-pixel-12px-ja.bin',
      ).readAsBytesSync(),
    );
    final has = {
      for (var n = 0; n < font.getUint32(0, Endian.little); n++)
        font.getUint32(4 + 12 * n, Endian.little),
    };
    expect(has, hasLength(greaterThan(38000)));
    expect([
      for (var rune = 0; rune <= 0x10ffff; rune++)
        if (pixelFontHas(rune) != has.contains(rune)) rune,
    ], isEmpty);
  });

  test('City Craft draws no lyrics with a translation of its own time', () {
    LyricContentLine at(int start, String text) =>
        _lines(text, start: start, end: start + 1000).single;
    bool draws(List<LyricContentLine> lyrics) =>
        sceneDrawsLyrics(kCityCraftScenePath, lyrics);
    expect(draws([at(1000, 'Hello'), at(2000, 'World')]), isTrue);
    expect(draws([at(1000, 'Hello'), at(1000, '你好')]), isFalse);
    expect(
      draws([at(1000, 'Hello'), at(5000, 'World'), at(1040, '你好')]),
      isFalse,
    );
    // The visualizer counts in seconds, where 50 ms can be a little less.
    for (final start in [1000, 5000, 60000]) {
      expect(draws([at(start, 'Hello'), at(start + 50, '你好')]), isFalse);
      expect(draws([at(start, 'Hello'), at(start + 51, '你好')]), isTrue);
    }
    expect(
      draws([at(5000, 'Hello'), at(5050, 'Hello'), at(5090, '你好')]),
      isFalse,
    );
    // Nothing is lost of these.
    expect(
      draws([at(1000, 'Hello'), at(1000, ''), at(1000, 'hello!')]),
      isTrue,
    );
  });

  test('City Craft draws only lyrics that the visualizer takes whole', () {
    bool draws(List<LyricContentLine> lyrics) =>
        sceneDrawsLyrics(kCityCraftScenePath, lyrics);
    expect(draws(_lines('a' * 240)), isTrue);
    expect(draws(_lines('a' * 241)), isFalse);
    final line = _lines('a').single;
    expect(draws(List.filled(2000, line)), isTrue);
    expect(draws(List.filled(2001, line)), isFalse);
  });

  testWidgets('sends the lyrics once, and takes them away', (tester) async {
    final page = _Page(tester);
    await page.show(const []);
    expect(page.sent, isEmpty);
    final lines = _lines('1');
    await page.show(lines);
    await page.show(lines);
    await page.show(_lines('2'));
    await page.show(const []);
    await page.show(const []);
    expect(page.sent, ['1', '2', '']);
  });

  testWidgets('follows the setting', (tester) async {
    final page = _Page(tester);
    await page.show(_lines('1'));
    page.scenes.setCityLyrics(CityLyrics.standing);
    expect(page.sent, ['1', '1 standing']);
  });

  testWidgets('takes them away under another page and when it goes', (
    tester,
  ) async {
    final page = _Page(tester);
    final lines = _lines('1');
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
      scenes.dispose();
    });
  }

  final WidgetTester tester;
  final scenes = _Scenes();
  final sent = <String>[];

  Future<void> show(List<LyricContentLine> lyrics, {bool covered = false}) =>
      tester.pumpWidget(
        ChangeNotifierProvider<VisualizerScenesProvider>.value(
          value: scenes,
          child: TickerMode(
            enabled: !covered,
            child: VisualizerLyrics(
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
