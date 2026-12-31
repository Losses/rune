import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/status.dart';
import '../../providers/visualizer_scenes.dart';
import '../../utils/playing_item.dart';
import '../../widgets/visualizer/visualizer_controller.dart';
import '../../widgets/visualizer/visualizer_lyrics.dart';

const _first = PlayingItem.inLibrary(1);
const _second = PlayingItem.inLibrary(2);

List<LyricContentLine> _lines(String text) => [
  LyricContentLine(
    startTime: 0,
    endTime: 5000,
    sections: [
      LyricContentLineSection(startTime: 0, endTime: 5000, content: text),
    ],
  ),
];

void main() {
  testWidgets('sends the lyrics while City Craft is on screen', (tester) async {
    final page = _Page(tester);
    await page.show();
    expect(page.sent, isEmpty);

    await page.scene(kCityCraftScenePath);
    expect(page.sent, ['1']);
    await page.scene('builtin:Armillary');
    expect(page.sent, ['1', '']);
  });

  testWidgets('takes them away when the song changes', (tester) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.status.playingItem = _second;
    await tester.pump();
    expect(page.sent, ['1', '', '2']);
    page.status.playingItem = null;
    await tester.pump();
    expect(page.sent, ['1', '', '2', '']);
  });

  testWidgets('drops lyrics that come after the song changed', (tester) async {
    final page = _Page(tester)..slow[_first] = Completer();
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.status.playingItem = _second;
    await tester.pump();
    page.slow[_first]!.complete(_lines('1'));
    await tester.pump();
    expect(page.sent, ['2']);
  });

  testWidgets('follows the setting', (tester) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.scenes.setCityLyrics(CityLyrics.standing);
    await tester.pump();
    expect(page.sent, ['1', '1 standing']);
    page.scenes.setCityLyrics(CityLyrics.off);
    await tester.pump();
    expect(page.sent.length, 3);
    expect(page.sent.last, isEmpty);
  });

  testWidgets('takes them away under another page and when it goes', (
    tester,
  ) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    await page.show(covered: true);
    expect(page.sent, ['1', '']);
    await page.show();
    expect(page.sent, ['1', '', '1']);
    await tester.pumpWidget(const SizedBox());
    expect(page.sent, ['1', '', '1', '']);
  });

  testWidgets('reads them again when online lyrics are toggled', (
    tester,
  ) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.online.add(true);
    await tester.pump();
    expect(page.sent, ['1', '1']);
  });

  testWidgets('drops online lyrics at once when they are turned off', (
    tester,
  ) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.slow[_first] = Completer();
    page.online.add(false);
    await tester.pump();
    expect(page.sent, ['1', '']);
    page.slow[_first]!.completeError(StateError('no lyrics'));
    await tester.pump();
    page.scenes.setCityLyrics(CityLyrics.standing);
    await tester.pump();
    expect(page.sent, ['1', '']);
  });

  testWidgets('takes them away when they cannot be read again', (tester) async {
    final page = _Page(tester);
    await page.show();
    await page.scene(kCityCraftScenePath);
    page.slow[_first] = Completer();
    page.online.add(true);
    page.slow[_first]!.completeError(StateError('no lyrics'));
    await tester.pump();
    expect(page.sent, ['1', '']);
  });

  testWidgets('asks for none where the library has no lyrics', (tester) async {
    final page = _Page(tester);
    await page.show();
    page.lyricsOffered = false;
    await page.scene(kCityCraftScenePath);
    expect(page.sent, isEmpty);
    expect(page.loads, 0);
  });
}

class _Page {
  _Page(this.tester) {
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox());
      await tester.pump(const Duration(seconds: 2));
      await online.close();
      controller.dispose();
      scenes.dispose();
      status.dispose();
      capabilities.dispose();
    });
  }

  final WidgetTester tester;
  final controller = VisualizerController();
  final status = _Status();
  final scenes = _Scenes();
  late final capabilities = _Capabilities(this);
  final online = StreamController<bool>.broadcast(sync: true);
  final slow = <PlayingItem, Completer<List<LyricContentLine>>>{};
  final sent = <String>[];
  bool lyricsOffered = true;
  int loads = 0;

  Future<void> scene(String path) async {
    controller.scenePath.value = path;
    await tester.pump();
  }

  Future<void> show({bool covered = false}) async {
    await tester.pumpWidget(
      MultiProvider(
        providers: [
          ChangeNotifierProvider<PlaybackStatusProvider>.value(value: status),
          ChangeNotifierProvider<VisualizerScenesProvider>.value(value: scenes),
          ChangeNotifierProvider<PlayingItemCapabilitiesProvider>.value(
            value: capabilities,
          ),
        ],
        child: TickerMode(
          enabled: !covered,
          child: VisualizerLyrics(
            controller: controller,
            onlineLyricsUpdates: online.stream,
            loadLyrics: (item) async {
              loads++;
              return slow[item]?.future ??
                  Future.value(_lines(item == _first ? '1' : '2'));
            },
            debugSend: (request) => sent.add(
              [
                for (final line in request.lines) line.sections.single.content,
                if (request.standing && request.lines.isNotEmpty) 'standing',
              ].join(' '),
            ),
          ),
        ),
      ),
    );
    await tester.pump();
  }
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

class _Capabilities extends ChangeNotifier
    implements PlayingItemCapabilitiesProvider {
  _Capabilities(this.page);

  final _Page page;

  @override
  RequestCapability capabilityFor(
    PlayingItem? item,
    RequestCapability Function(PlayingItemCapabilities capabilities) select,
  ) => page.lyricsOffered
      ? const RequestCapabilityAvailable()
      : const RequestCapabilityHidden();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _Status extends ChangeNotifier implements PlaybackStatusProvider {
  PlayingItem? _item = _first;

  @override
  PlayingItem? get playingItem => _item;

  set playingItem(PlayingItem? item) {
    _item = item;
    notifyListeners();
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
