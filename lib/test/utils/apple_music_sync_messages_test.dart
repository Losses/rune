import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/utils/apple_music_sync_messages.dart';

final _en = lookupAppLocalizations(const Locale('en'));

/// A summary of a sync that changed [changed] items both ways, with the other
/// counts given.
AppleMusicSyncSummary _summary({
  int changed = 0,
  int unsyncedTracks = 0,
  int failedItems = 0,
  int localOnlyRemovals = 0,
  int localOnlyReorders = 0,
  int localOnlyRenames = 0,
  int localOnlyRegroups = 0,
  int localOnlyDeletedPlaylists = 0,
  int localOnlyKeptPlaylists = 0,
  int readOnlyPlaylistEdits = 0,
  int localOnlyLikes = 0,
  bool accountChanged = false,
  int unconfirmedTracks = 0,
  List<String> waitingPlaylists = const [],
  List<String> mismatchedPlaylists = const [],
  List<String> waitingFolders = const [],
  bool waitingMixesPlaylist = false,
  List<String> failedItemDetails = const [],
  int failedItemDetailsOmitted = 0,
}) => AppleMusicSyncSummary(
  likesPushed: changed,
  unlikesPushed: changed,
  likesPulled: changed,
  unlikesPulled: changed,
  playlistsCreated: changed,
  playlistsPulled: changed,
  playlistsRemoved: changed,
  playlistsUpdated: changed,
  tracksPushed: changed,
  tracksPulled: changed,
  tracksRemoved: changed,
  holdingTracksPushed: changed,
  unsyncedTracks: unsyncedTracks,
  failedItems: failedItems,
  failedItemDetails: failedItemDetails,
  failedItemDetailsOmitted: failedItemDetailsOmitted,
  localOnlyRemovals: localOnlyRemovals,
  localOnlyReorders: localOnlyReorders,
  localOnlyRenames: localOnlyRenames,
  localOnlyRegroups: localOnlyRegroups,
  localOnlyDeletedPlaylists: localOnlyDeletedPlaylists,
  localOnlyKeptPlaylists: localOnlyKeptPlaylists,
  readOnlyPlaylistEdits: readOnlyPlaylistEdits,
  localOnlyLikes: localOnlyLikes,
  accountChanged: accountChanged,
  unconfirmedTracks: unconfirmedTracks,
  waitingPlaylists: waitingPlaylists,
  mismatchedPlaylists: mismatchedPlaylists,
  waitingFolders: waitingFolders,
  waitingMixesPlaylist: waitingMixesPlaylist,
);

void main() {
  group('the report of an Apple Music sync', () {
    test('is nothing when both sides were made the same', () {
      expect(appleMusicSyncReport(_en, _summary()), isNull);
      expect(appleMusicSyncReport(_en, _summary(changed: 7)), isNull);
    });

    test('says why changes stay in Rune, then counts each kind of them', () {
      expect(
        appleMusicSyncReport(
          _en,
          _summary(
            changed: 3,
            localOnlyRemovals: 2,
            localOnlyReorders: 1,
            localOnlyRenames: 1,
            localOnlyRegroups: 2,
            localOnlyDeletedPlaylists: 1,
            localOnlyKeptPlaylists: 1,
            readOnlyPlaylistEdits: 3,
            unsyncedTracks: 1,
            failedItems: 4,
          ),
        ),
        "Apple Music doesn't let apps remove tracks from playlists, or "
        'reorder, rename, move, or delete playlists, so these changes stay in '
        'Rune only.\n'
        '\n'
        '2 tracks you removed from playlists in Rune are still on Apple Music.\n'
        '1 playlist you reordered in Rune keeps its previous order on Apple Music.\n'
        '1 playlist you renamed in Rune keeps its previous name on Apple Music.\n'
        '2 playlists you moved to other groups in Rune stay in their previous '
        'folders on Apple Music.\n'
        '1 playlist you deleted in Rune is still on Apple Music.\n'
        'Rune kept 1 playlist deleted on Apple Music because you '
        'changed it.\n'
        "Rune kept 3 tracks in Rune only because Apple Music doesn't let you "
        'edit those playlists.\n'
        "1 track isn't in the Apple Music catalog, so Rune couldn't add it "
        'to Apple Music.\n'
        "Rune couldn't sync 4 items and will try again on the next sync.",
      );
    });

    test('leaves out the kinds that did not happen', () {
      expect(
        appleMusicSyncReport(_en, _summary(localOnlyRenames: 3)),
        '${_en.appleMusicSyncLocalOnlyIntro}\n'
        '\n'
        '3 playlists you renamed in Rune keep their previous names on Apple Music.',
      );
    });

    test('of items that were not synced alone does not speak of Apple '
        'Music limits', () {
      expect(
        appleMusicSyncReport(
          _en,
          _summary(changed: 2, failedItems: 1, unsyncedTracks: 2),
        ),
        "2 tracks aren't in the Apple Music catalog, so Rune couldn't add "
        'them to Apple Music.\n'
        "Rune couldn't sync 1 item and will try again on the next sync.",
      );
    });

    test('tells of likes kept from a dislike and of another account', () {
      expect(
        appleMusicSyncReport(
          _en,
          _summary(localOnlyLikes: 2, accountChanged: true),
        ),
        '${_en.appleMusicSyncAccountChanged}\n'
        '\n'
        '2 tracks you like in Rune are disliked on Apple Music, so their likes '
        'stay in Rune only.',
      );
      expect(
        appleMusicSyncReport(_en, _summary(changed: 1, accountChanged: true)),
        _en.appleMusicSyncAccountChanged,
      );
    });

    test('tells of songs Apple did not show once sent', () {
      expect(
        appleMusicSyncReport(_en, _summary(unconfirmedTracks: 2)),
        "Rune sent 2 tracks to Apple Music, but Apple Music doesn't show "
        'them, so they stay in Rune only.',
      );
    });

    test('names the playlists asked of Apple that it does not show yet', () {
      expect(
        appleMusicSyncReport(
          _en,
          _summary(waitingPlaylists: ['Road Trip', 'Gym']),
        ),
        'Waiting for Apple Music to show these new playlists before syncing: '
        'Road Trip, Gym. Rename them or move them to another group in Rune to '
        'retry.',
      );
      expect(
        appleMusicSyncReport(_en, _summary(waitingPlaylists: ['Gym'])),
        'Waiting for Apple Music to show this new playlist before syncing: '
        'Gym. Rename it or move it to another group in Rune to retry.',
      );
      final zhHans = lookupAppLocalizations(
        const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      );
      expect(
        appleMusicSyncReport(zhHans, _summary(waitingPlaylists: ['公路', '健身'])),
        'Rune 已请求 Apple Music 创建以下播放列表，但 Apple Music 尚未显示，因此'
        '暂未同步：公路、健身。Apple Music 显示后即会同步。如不想再等，可在 Rune '
        '中给播放列表改名或移到其他分组，Rune 会重新创建；之后如果 Apple Music 显示'
        '出原来的播放列表，它会作为单独的播放列表导入。',
      );
    });

    test(
      'tells the playlists asked for whose name Apple holds other songs',
      () {
        expect(
          appleMusicSyncReport(_en, _summary(mismatchedPlaylists: ['Gym'])),
          "Apple Music has a playlist with the same name, but Rune can't "
          'confirm its tracks match: Gym. Rename or move it in Rune to create '
          'a new copy.',
        );
        expect(
          appleMusicSyncReport(
            _en,
            _summary(mismatchedPlaylists: ['Road Trip', 'Gym']),
          ),
          "Apple Music has playlists with the same names, but Rune can't "
          'confirm their tracks match: Road Trip, Gym. Rename or move them in '
          'Rune to create new copies.',
        );
        final zhHans = lookupAppLocalizations(
          const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
        );
        expect(
          appleMusicSyncReport(zhHans, _summary(mismatchedPlaylists: ['健身'])),
          'Apple Music 上已有与以下播放列表同名的播放列表，但 Rune 无法确认其中的歌曲与'
          '请求创建的完全一致，因此暂未同步：健身。Apple Music 显示出歌曲完全一致的同名'
          '播放列表后即会同步。如不想再等，可在 Rune 中给播放列表改名或移到其他分组，'
          'Rune 会重新创建，Apple Music 上的那张会作为单独的播放列表导入。',
        );
      },
    );

    test('names the folders asked of Apple that it does not show yet', () {
      expect(
        appleMusicSyncReport(_en, _summary(waitingFolders: ['Work'])),
        'Waiting for Apple Music to show this new folder before syncing its '
        'playlists: Work. Move those playlists to another group in Rune to '
        'stop waiting.',
      );
      expect(
        appleMusicSyncReport(
          _en,
          _summary(waitingFolders: ['Work', 'Work / Focus']),
        ),
        'Waiting for Apple Music to show these new folders before syncing '
        'their playlists: Work, Work / Focus. Move those playlists to another '
        'group in Rune to stop waiting.',
      );
      final zhHans = lookupAppLocalizations(
        const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      );
      expect(
        appleMusicSyncReport(zhHans, _summary(waitingFolders: ['工作', '学习'])),
        'Rune 已请求 Apple Music 创建以下文件夹，但 Apple Music 尚未显示，因此'
        '其中的播放列表暂未在 Apple Music 上创建：工作、学习。Apple Music 显示后'
        '即会创建。如不想再等，可在 Rune 中把这些播放列表移到其他分组。',
      );
    });

    test('lists names with the ideographic comma in Japanese', () {
      for (final locale in const [
        Locale('ja'),
        Locale.fromSubtags(languageCode: 'ja', scriptCode: 'Kana'),
        Locale.fromSubtags(languageCode: 'ja', scriptCode: 'Nise'),
      ]) {
        final ja = lookupAppLocalizations(locale);
        for (final summary in [
          _summary(waitingPlaylists: ['公路', '健身']),
          _summary(mismatchedPlaylists: ['公路', '健身']),
          _summary(waitingFolders: ['公路', '健身']),
        ]) {
          expect(
            appleMusicSyncReport(ja, summary),
            contains('公路、健身'),
            reason: '$locale',
          );
        }
      }
    });

    test('tells of the playlist of mixes asked of Apple that it does not '
        'show yet, and how to stop waiting', () {
      expect(
        appleMusicSyncReport(_en, _summary(waitingMixesPlaylist: true)),
        'Waiting for Apple Music to show the Rune Mixes playlist before '
        'syncing your mixes. Turn off Sync mixes to Apple Music to stop '
        'waiting.',
      );
      final zh = lookupAppLocalizations(const Locale('zh'));
      expect(
        appleMusicSyncReport(zh, _summary(waitingMixesPlaylist: true)),
        'Rune 已請求 Apple Music 建立 Rune Mixes 播放列表，但 Apple Music 尚未'
        '顯示，因此 Mix 中的歌曲暫未同步。Apple Music 顯示後即會同步。如不想'
        '再等，可關閉「同步 Mix 到 Apple Music」。',
      );
    });

    test('is written in the language of the app', () {
      final zhHans = lookupAppLocalizations(
        const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      );
      expect(
        appleMusicSyncReport(zhHans, _summary(localOnlyRemovals: 1)),
        '${zhHans.appleMusicSyncLocalOnlyIntro}\n'
        '\n'
        '您在 Rune 中从播放列表移除的 1 首歌曲仍在 Apple Music 中。',
      );
    });
  });

  group('the technical details of an Apple Music sync', () {
    SyncAppleMusicLibraryResponse response({
      String? failureDetail,
      List<String> items = const [],
      int omitted = 0,
    }) => SyncAppleMusicLibraryResponse(
      failure: failureDetail == null ? null : AppleMusicSyncFailure.unavailable,
      failureDetail: failureDetail,
      summary: _summary(
        failedItems: items.length + omitted,
        failedItemDetails: items,
        failedItemDetailsOmitted: omitted,
      ),
    );

    test('are null when the hub tells none', () {
      expect(appleMusicSyncDetails(response()), isNull);
      expect(appleMusicSyncDetails(response(failureDetail: '')), isNull);
    });

    test('put the failure first, then each item, one to a line', () {
      expect(
        appleMusicSyncDetails(
          response(
            failureDetail: 'Apple Music is unavailable: status 503',
            items: ['could not like a song: status 500', 'second item'],
          ),
        ),
        'Apple Music is unavailable: status 503\n'
        'could not like a song: status 500\n'
        'second item',
      );
    });

    test('count the items left out last', () {
      expect(
        appleMusicSyncDetails(response(items: ['an item'], omitted: 5)),
        'an item\n… +5',
      );
      expect(appleMusicSyncDetails(response(omitted: 3)), '… +3');
    });
  });

  group('the message of a failed Apple Music sync', () {
    test('says what to do for each failure', () {
      expect(
        {
          for (final failure in AppleMusicSyncFailure.values)
            failure: appleMusicSyncFailureMessage(_en, failure),
        },
        {
          AppleMusicSyncFailure.notFound: _en.requestItemMissing,
          AppleMusicSyncFailure.notAppleMusic: _en.requestInvalid,
          AppleMusicSyncFailure.signInRequired:
              _en.appleMusicSyncSignInRequired,
          AppleMusicSyncFailure.unavailable: _en.appleMusicUnreachable,
          AppleMusicSyncFailure.refused: _en.appleMusicSyncRefused,
          AppleMusicSyncFailure.unexpectedResponse:
              _en.appleMusicUnexpectedResponse,
          AppleMusicSyncFailure.interrupted: _en.appleMusicSyncInterrupted,
          AppleMusicSyncFailure.localRecordsUnavailable:
              _en.appleMusicSyncLocalRecordsUnavailable,
        },
      );
    });
  });
}
