import 'dart:convert';
import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';

import 'package:rune/bindings/bindings.dart';
import 'package:rune/main.dart' as app;
import 'package:rune/providers/library_manager.dart';
import 'package:rune/screens/history/collection/history_entity_statistics.dart';
import 'package:rune/screens/history/cosmos/cosmos_sky.dart';
import 'package:rune/screens/history/history_entity.dart';
import 'package:rune/screens/history/history_home.dart';
import 'package:rune/screens/history/history_route_parameters.dart';
import 'package:rune/screens/history/overview/history_overview.dart';
import 'package:rune/screens/history/widgets/history_raw_widgets.dart';
import 'package:rune/screens/home/widgets/welcome.dart';
import 'package:rune/utils/api/history/history_api.dart';
import 'package:rune/utils/api/operate_playback_with_mix_query.dart';
import 'package:rune/utils/api/query_mix_tracks.dart';
import 'package:rune/utils/l10n.dart';
import 'package:rune/utils/query_list.dart';
import 'package:rune/utils/router/navigation.dart';

import 'runtime_probe_support.dart';

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  binding.framePolicy = LiveTestWidgetsFlutterBindingFramePolicy.benchmarkLive;
  if (Platform.isMacOS) binding.deferFirstFrame();
  testWidgets(
    'a finished listen updates History and opens the same track in Cosmos',
    (tester) async {
      final root = await Directory.systemTemp.createTemp('rune-history-');
      final support = await Directory('${root.path}/config').create();
      final music = await Directory('${root.path}/Music').create();
      final dispatcher = binding.platformDispatcher;
      final oldPaths = PathProviderPlatform.instance;
      final oldOnError = dispatcher.onError;
      final oldBrightness = dispatcher.onPlatformBrightnessChanged;
      PathProviderPlatform.instance = _HistoryPaths(support.path);
      addTearDown(() async {
        PathProviderPlatform.instance = oldPaths;
        dispatcher.onError = oldOnError;
        dispatcher.onPlatformBrightnessChanged = oldBrightness;
        try {
          await root.delete(recursive: true);
        } on FileSystemException catch (error) {
          if (!Platform.isWindows || error.osError?.errorCode != 32) rethrow;
          debugPrint(
            'Windows is still closing the test library at ${root.path}',
          );
        }
      });

      // Three seconds of silent mono FLAC with title, artist and album tags.
      // No pre-existing history, analysis, media database or cover is supplied.
      await File('${music.path}/sample.flac').writeAsBytes(
        base64Decode(
          'ZkxhQwAAACIQABAAAAALAAANAfQA8AAAXcB4PuPhuJFsgnNExHexQQOHhAAAaSAAAABy'
          'ZWZlcmVuY2UgbGliRkxBQyAxLjUuMCAyMDI1MDIxMQMAAAAQAAAAVElUTEU9QWZ0ZXIg'
          'UmFpbhIAAABBUlRJU1Q9Tm9ydGggUmlkZ2UTAAAAQUxCVU09U3VtbWVyIExpZ2h0c//4'
          'xAgABAAAAPhU//jECAEDAAAAlCz/+MQIAgoAAAAgpP/4xAgDDQAAAEzc//jECAQYAAAA'
          'ybH/+HQIBQ2/iAAAACCz',
        ),
      );
      try {
        final welcome = find.byType(WelcomePage);
        app.main(const []);
        try {
          await probeWait(
            tester,
            () => welcome.evaluate().isNotEmpty,
            'first launch',
          );
        } finally {
          if (Platform.isMacOS) binding.allowFirstFrame();
        }
        final manager = tester.element(welcome).read<LibraryManagerProvider>();
        final registered = await app.libraryRegistry.registerLocalFolder(
          music.path,
          'Listening test',
          LibraryInitializeMode.portable,
        );
        final recordId = registered.record!.recordId;
        await app.libraryRegistry.open(recordId);
        await manager.scanLibrary(recordId);
        expect(
          await manager.waitForScanToComplete(recordId),
          TaskStatus.finished,
        );
        $$replace('/library');
        await probeWait(
          tester,
          () => $hasLibraryNavigator,
          'library navigation',
        );
        expect((await fetchHistoryJumpList()).totalPlays, 0);
        $push(historyRoute);
        final empty = find.byWidgetPredicate(
          (w) => w is HistoryRawStateBanner && w.isEmpty,
        );
        await probeWait(
          tester,
          () => empty.evaluate().isNotEmpty,
          'the empty history report',
        );
        const all = QueryList([('lib::all', 'true')]);
        final item = (await queryMixTracks(all)).single;
        expect(item.title, 'After Rain');
        await operatePlaybackWithMixQuery(
          queries: all,
          playbackMode: PlaybackMode.sequential,
          hintPosition: 0,
          initialPlaybackId: item.id,
          instantlyPlay: true,
          operateMode: PlaylistOperateMode.replace,
          fallbackPlayingItems: const [],
        );

        // Wait for the open page to receive HistoryChanged from Rust. Do not
        // refresh the report or reopen it to make this assertion pass.
        final overview = find.byType(HistoryOverview);
        await probeWait(
          tester,
          () => overview.evaluate().isNotEmpty,
          'the first recorded listen',
        );
        final report = tester.widget<HistoryOverview>(overview).core;
        expect(report.plays, 1);
        expect(report.topArtists.single.name, 'North Ridge');
        final s = S.of(tester.element(find.byType(HistoryHomePage)));
        Finder action(String prefix) => find.byWidgetPredicate(
          (w) => w is HistoryAction && w.label.startsWith('$prefix,'),
        );
        final artist = action(s.historyTopArtist);
        Future<void> openArtist() async {
          await tester.ensureVisible(artist);
          await probeWait(
            tester,
            () => artist.hitTestable().evaluate().isNotEmpty,
            'artist tile',
          );
          await tester.tap(artist);
          final figures = find.byType(HistoryEntityFigures);
          await probeWait(
            tester,
            () => figures.evaluate().isNotEmpty,
            'artist statistics',
          );
          final stats = tester.widget<HistoryEntityFigures>(figures);
          expect(stats.report.entity.kind, HistoryEntityKindSignal.artist);
          expect(stats.report.plays, 1);
          expect(stats.rank, 1);
        }

        await openArtist();
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await probeWait(
          tester,
          () => find.byType(HistoryEntityPage).evaluate().isEmpty,
          'dismissal of the artist panel',
        );
        await openArtist();
        final locate = action(s.historyLocateInCosmos);
        await probeWait(
          tester,
          () => locate.hitTestable().evaluate().isNotEmpty,
          'locate in Cosmos',
        );
        await tester.tap(locate);
        final sky = find.byType(CosmosSky);
        await probeWait(
          tester,
          () =>
              sky.evaluate().isNotEmpty &&
              tester.widget<CosmosSky>(sky).selected >= 0,
          'selection on the map',
        );
        final selection = tester.widget<CosmosSky>(sky);
        expect(selection.map.id(selection.selected), item.id);
        expect(selection.map.plays(selection.selected), 1);

        // The artist link opens Nearby. Its local entry must consume Escape
        // before the shared router can leave Cosmos or change the selection.
        expect(selection.drawerOpen, isTrue);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await probeWait(
          tester,
          () =>
              sky.evaluate().isNotEmpty &&
              !tester.widget<CosmosSky>(sky).drawerOpen &&
              tester.widget<CosmosSky>(sky).focusNode.hasPrimaryFocus,
          'fold the pane and restore focus to the sky',
        );
        await tester.sendKeyEvent(LogicalKeyboardKey.keyI);
        await probeWait(
          tester,
          () => tester.widget<CosmosSky>(sky).drawerOpen,
          'reopen Nearby with the keyboard',
        );
        final reopened = tester.widget<CosmosSky>(sky);
        expect(reopened.map.id(reopened.selected), item.id);
      } finally {
        try {
          await tester.pumpWidget(const SizedBox.shrink());
        } finally {
          finalizeRust();
        }
      }
    },
    timeout: const Timeout(Duration(minutes: 4)),
  );
}

class _HistoryPaths extends PathProviderPlatform {
  _HistoryPaths(this.path);
  final String path;

  @override
  Future<String> getApplicationDocumentsPath() async => path;
  @override
  Future<String> getApplicationSupportPath() async => path;
  @override
  Future<String> getTemporaryPath() async => path;
}
