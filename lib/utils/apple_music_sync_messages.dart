import '../bindings/bindings.dart';
import '../l10n/app_localizations.dart';

/// The message for a sync of an Apple Music library the user asked for that
/// failed.
String appleMusicSyncFailureMessage(
  AppLocalizations s,
  AppleMusicSyncFailure failure,
) => switch (failure) {
  AppleMusicSyncFailure.notFound => s.requestItemMissing,
  AppleMusicSyncFailure.notAppleMusic => s.requestInvalid,
  AppleMusicSyncFailure.signInRequired => s.appleMusicSyncSignInRequired,
  AppleMusicSyncFailure.unavailable => s.appleMusicUnreachable,
  AppleMusicSyncFailure.refused => s.appleMusicSyncRefused,
  AppleMusicSyncFailure.unexpectedResponse => s.appleMusicUnexpectedResponse,
  AppleMusicSyncFailure.interrupted => s.appleMusicSyncInterrupted,
  AppleMusicSyncFailure.localRecordsUnavailable =>
    s.appleMusicSyncLocalRecordsUnavailable,
};

/// What a sync of an Apple Music library that ended could not make the same on
/// both sides, one line for each kind of change, or null when it has nothing
/// to tell. The changes that stay in Rune only, as Apple's API cannot make
/// them, come first, after a line that says why.
String? appleMusicSyncReport(
  AppLocalizations s,
  AppleMusicSyncSummary summary,
) {
  final localOnly = [
    if (summary.localOnlyRemovals > 0)
      s.appleMusicSyncLocalOnlyRemovals(summary.localOnlyRemovals),
    if (summary.localOnlyReorders > 0)
      s.appleMusicSyncLocalOnlyReorders(summary.localOnlyReorders),
    if (summary.localOnlyRenames > 0)
      s.appleMusicSyncLocalOnlyRenames(summary.localOnlyRenames),
    if (summary.localOnlyRegroups > 0)
      s.appleMusicSyncLocalOnlyRegroups(summary.localOnlyRegroups),
    if (summary.localOnlyDeletedPlaylists > 0)
      s.appleMusicSyncLocalOnlyDeletedPlaylists(
        summary.localOnlyDeletedPlaylists,
      ),
    if (summary.localOnlyKeptPlaylists > 0)
      s.appleMusicSyncLocalOnlyKeptPlaylists(summary.localOnlyKeptPlaylists),
    if (summary.readOnlyPlaylistEdits > 0)
      s.appleMusicSyncReadOnlyPlaylistEdits(summary.readOnlyPlaylistEdits),
  ];
  final notSynced = [
    if (summary.localOnlyLikes > 0)
      s.appleMusicSyncLocalOnlyLikes(summary.localOnlyLikes),
    if (summary.unconfirmedTracks > 0)
      s.appleMusicSyncUnconfirmedTracks(summary.unconfirmedTracks),
    if (summary.waitingPlaylists.isNotEmpty)
      s.appleMusicSyncWaitingPlaylists(
        summary.waitingPlaylists.length,
        summary.waitingPlaylists.join(
          s.localeName.startsWith('zh') ? '、' : ', ',
        ),
      ),
    if (summary.waitingFolders.isNotEmpty)
      s.appleMusicSyncWaitingFolders(
        summary.waitingFolders.length,
        summary.waitingFolders.join(s.localeName.startsWith('zh') ? '、' : ', '),
      ),
    if (summary.waitingMixesPlaylist) s.appleMusicSyncWaitingMixesPlaylist,
    if (summary.owedRemovals.length == 1)
      s.appleMusicSyncOwedRemovalsOfOneSong(
        summary.owedRemovals.single.count,
        summary.owedRemovals.single.song,
        summary.owedRemovals.single.playlist,
      )
    else if (summary.owedRemovals.isNotEmpty)
      s.appleMusicSyncOwedRemovals(
        summary.owedRemovals.length,
        summary.owedRemovals
            .map(
              (owed) => s.appleMusicSyncOwedRemoval(
                owed.count,
                owed.song,
                owed.playlist,
              ),
            )
            .join(s.localeName.startsWith('zh') ? '、' : ', '),
      ),
    if (summary.unsyncedTracks > 0)
      s.appleMusicSyncUnsyncedTracks(summary.unsyncedTracks),
    if (summary.failedItems > 0)
      s.appleMusicSyncFailedItems(summary.failedItems),
  ];
  if (localOnly.isEmpty && notSynced.isEmpty && !summary.accountChanged) {
    return null;
  }
  return [
    if (summary.accountChanged) s.appleMusicSyncAccountChanged,
    if (localOnly.isNotEmpty) s.appleMusicSyncLocalOnlyIntro,
    if (localOnly.isNotEmpty || notSynced.isNotEmpty)
      [...localOnly, ...notSynced].join('\n'),
  ].join('\n\n');
}
