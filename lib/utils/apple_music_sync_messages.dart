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

/// The technical reason a sync of an Apple Music library failed and why each
/// item it counted as failed was not synced, in English as the hub tells them,
/// one to a line, or null when it tells none.
String? appleMusicSyncDetails(SyncAppleMusicLibraryResponse response) {
  final summary = response.summary;
  final lines = [
    if (response.failureDetail != null && response.failureDetail!.isNotEmpty)
      response.failureDetail!,
    ...summary.failedItemDetails,
    if (summary.failedItemDetailsOmitted > 0)
      '… +${summary.failedItemDetailsOmitted}',
  ];
  return lines.isEmpty ? null : lines.join('\n');
}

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
        summary.waitingPlaylists.join(_nameSeparator(s)),
      ),
    if (summary.mismatchedPlaylists.isNotEmpty)
      s.appleMusicSyncMismatchedPlaylists(
        summary.mismatchedPlaylists.length,
        summary.mismatchedPlaylists.join(_nameSeparator(s)),
      ),
    if (summary.waitingFolders.isNotEmpty)
      s.appleMusicSyncWaitingFolders(
        summary.waitingFolders.length,
        summary.waitingFolders.join(_nameSeparator(s)),
      ),
    if (summary.waitingMixesPlaylist) s.appleMusicSyncWaitingMixesPlaylist,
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

/// The separator that joins playlist and folder names inside a report line:
/// the ideographic comma in Chinese and Japanese, a comma elsewhere.
String _nameSeparator(AppLocalizations s) =>
    s.localeName.startsWith('zh') || s.localeName.startsWith('ja')
        ? '、'
        : ', ';
