import 'dart:async';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/screens/cover_wall/widgets/large_screen_playing_track.dart';

RustSignalPack<PlaybackStatus> _playingStatus({
  required String artist,
  required String album,
  required String title,
}) => RustSignalPack(
  PlaybackStatus(
    sessionId: 'local',
    state: PlaybackState.playing,
    progressSeconds: 12,
    progressPercentage: 0.1,
    artist: artist,
    album: album,
    title: title,
    duration: 240,
    index: 0,
    item: 'in_library:1',
    playbackMode: PlaybackMode.sequential,
    ready: true,
    buffering: false,
    coverArtPath: '',
    libPath: '/music',
  ),
  Uint8List(0),
);

void main() {
  testWidgets(
    'LargeScreenPlayingTrack ellipsizes long artist, album, and title without overflow',
    (tester) async {
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(800, 600);
      addTearDown(tester.view.reset);

      final messages = StreamController<RustSignalPack<PlaybackStatus>>(
        sync: true,
      );
      addTearDown(messages.close);
      final status = PlaybackStatusProvider(
        statusStream: messages.stream,
      );
      addTearDown(status.dispose);

      final longArtists = List.generate(
        20,
        (i) => 'Featured Symphonic Ensemble Artist Number ${i + 1}',
      ).join(', ');
      final longAlbum =
          'Complete Orchestral Anthology Deluxe Anniversary Edition ' * 4;
      final longTitle =
          'Movement IV: Allegro Con Fuoco (Live Concert Recording Remastered) ' *
          4;

      final overflowErrors = <FlutterErrorDetails>[];
      final previousOnError = FlutterError.onError;
      FlutterError.onError = (details) {
        overflowErrors.add(details);
      };
      addTearDown(() => FlutterError.onError = previousOnError);

      await tester.pumpWidget(
        ChangeNotifierProvider<PlaybackStatusProvider>.value(
          value: status,
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: const Stack(
              alignment: Alignment.bottomCenter,
              children: [
                SafeArea(bottom: false, child: LargeScreenPlayingTrack()),
              ],
            ),
          ),
        ),
      );

      messages.add(
        _playingStatus(
          artist: longArtists,
          album: longAlbum,
          title: longTitle,
        ),
      );
      await tester.pump();
      await tester.pump();

      expect(overflowErrors, isEmpty);
      expect(tester.takeException(), isNull);

      final artistWidget = tester.widget<Text>(find.text(longArtists));
      final albumWidget = tester.widget<Text>(find.text(longAlbum));
      final titleWidget = tester.widget<Text>(find.text(longTitle));

      expect(artistWidget.maxLines, 1);
      expect(artistWidget.overflow, TextOverflow.ellipsis);
      expect(albumWidget.maxLines, 1);
      expect(albumWidget.overflow, TextOverflow.ellipsis);
      expect(titleWidget.maxLines, 1);
      expect(titleWidget.overflow, TextOverflow.ellipsis);

      final artistRect = tester.getRect(find.text(longArtists));
      expect(artistRect.right, lessThanOrEqualTo(800));
    },
  );
}
