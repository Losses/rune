import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/apple_music_sign_in.dart';
import '../../utils/apple_music_sync_messages.dart';
import '../../utils/device_sign_in.dart';
import '../../utils/dialogs/add_library/add_library_guide.dart';
import '../../utils/dialogs/device_sign_in/device_sign_in_dialog.dart';
import '../../utils/dialogs/failed_to_initialize_library.dart';
import '../../utils/library_sign_in.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/library_task_button.dart';
import '../../widgets/settings/settings_action_block.dart';
import '../../widgets/settings/settings_box_toggle.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/settings/settings_tile_title.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../providers/library_registry.dart';
import '../../providers/library_manager.dart';
import '../../providers/broadcast.dart';
import '../../bindings/bindings.dart';
import '../../utils/api/library_registry.dart';
import '../../utils/api/online_lyrics.dart';
import '../../utils/api/get_sync_settings.dart';
import '../../utils/api/set_sync_settings.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/share_sync_messages.dart';
import '../../utils/library_ui/library_ui_state.dart';
import '../../utils/dialogs/information/error.dart';
import '../../utils/dialogs/information/information.dart';

import '../../l10n/app_localizations.dart';

import 'utils/show_apple_music_sync_dialog.dart';
import 'utils/show_reset_library_dialog.dart';
import 'widgets/apple_music_sync_button.dart';
import 'widgets/peer_sync_button.dart';
import 'widgets/share_sync_button.dart';

class SettingsLibraryPage extends StatefulWidget {
  const SettingsLibraryPage({
    super.key,
    this.loadLibraries,
    this.loadSyncSettings = getSyncSettings,
    this.saveSyncSettings = setSyncSettings,
    this.onResetOnlineLyrics = resetOnlineLyrics,
  });

  final Future<ListLocalLibrariesResponse> Function()? loadLibraries;
  final Future<GetSyncSettingsResponse> Function() loadSyncSettings;
  final Future<void> Function(SyncSettingsChange change) saveSyncSettings;
  final Future<void> Function() onResetOnlineLyrics;

  @override
  State<SettingsLibraryPage> createState() => _SettingsLibraryPageState();
}

class _SettingsLibraryPageState extends State<SettingsLibraryPage> {
  String selectedItem = '';

  List<LocalLibrary> registeredLibraries = [];
  GetSyncSettingsResponse? syncSettings;
  bool savingAutoShareSync = false;
  bool syncSettingsRequested = false;
  // Whether the dialog that confirms an Apple Music sync is open.
  bool _confirmingSync = false;
  StreamSubscription? _contentSubscription;

  @override
  void initState() {
    super.initState();
    _loadLibraries();
    _contentSubscription = LibraryContentChanged.rustSignalStream.listen((_) {
      _loadLibraries();
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) {
        Provider.of<BroadcastProvider>(context, listen: false).fetchUsers();
      }
    });
  }

  void _loadLibraries() {
    (widget.loadLibraries?.call() ?? listLocalLibraries())
        .then((response) {
          if (mounted) setState(() => registeredLibraries = response.libraries);
        })
        .catchError((Object error) {
          debugPrint('Could not load libraries: $error');
        });
  }

  @override
  void dispose() {
    _contentSubscription?.cancel();
    super.dispose();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // The sync settings are only shown beside a library stored in a shared
    // folder, so they are loaded when the first such library is listed.
    final hasShareLibrary = Provider.of<LibraryRegistryProvider>(
      context,
    ).records.any((record) => record.shareSync);
    if (hasShareLibrary && !syncSettingsRequested) {
      syncSettingsRequested = true;
      _loadSyncSettings();
    }
  }

  Future<void> _loadSyncSettings() async {
    try {
      final settings = await widget.loadSyncSettings();
      if (mounted) setState(() => syncSettings = settings);
    } catch (error) {
      if (!mounted) return;
      await showErrorDialog(
        context: context,
        title: S.of(context).autoShareSync,
        errorMessage: requestErrorText(S.of(context), error),
      );
    }
  }

  Future<void> _setAutoShareSync(bool enabled) async {
    setState(() => savingAutoShareSync = true);
    try {
      try {
        // The other settings are changed on the Devices page, so only this
        // one is sent and only this one is replaced in what is shown.
        final change = SyncSettingsChange(autoShareSync: enabled);
        await widget.saveSyncSettings(change);
        final shown = syncSettings;
        if (mounted && shown != null) {
          setState(() => syncSettings = change.applyTo(shown));
        }
      } finally {
        if (mounted) setState(() => savingAutoShareSync = false);
      }
    } catch (error) {
      if (!mounted) return;
      await showErrorDialog(
        context: context,
        title: S.of(context).autoShareSync,
        errorMessage: requestErrorText(S.of(context), error),
      );
    }
  }

  /// Syncs a library with its shared folder and reports a failure here: the
  /// hub announces a failed sync it was asked for to nobody else.
  Future<void> _syncShareLibrary(String libraryId) async {
    final libraryManager = Provider.of<LibraryManagerProvider>(
      context,
      listen: false,
    );
    String? message;
    try {
      final failure = await libraryManager.syncShareLibrary(libraryId);
      if (!mounted || failure == null) return;
      message = requestedShareSyncFailureMessage(S.of(context), failure);
    } catch (error) {
      if (!mounted) return;
      message = requestErrorText(S.of(context), error);
    }
    await showErrorDialog(
      context: context,
      title: S.of(context).syncNow,
      errorMessage: message,
    );
  }

  /// Asks the user to confirm a sync of the Apple Music library of [record],
  /// and starts it when they do. The dialog closes at once: the sync runs on
  /// from there, and its progress shows on the sync button. Only one dialog
  /// is open at a time.
  Future<void> _confirmAppleMusicSync(LibraryRecordSummary record) async {
    if (_confirmingSync) return;
    _confirmingSync = true;
    bool? confirmed;
    try {
      confirmed = await showAppleMusicSyncDialog(
        context,
        recordId: record.recordId,
        recorded: record.syncMixes,
        onMixesChanged: (enabled) =>
            _setAppleMusicSyncMixes(record.recordId, enabled, record.syncMixes),
      );
    } finally {
      _confirmingSync = false;
    }
    if (confirmed != true || !mounted) return;
    unawaited(_syncAppleMusicLibrary(record.recordId));
  }

  /// Syncs the Apple Music library of [recordId] with the user's Apple Music
  /// account, and tells here how it went: the hub announces nothing about a
  /// sync it was asked for but the content it changed, which reloads the page.
  /// The library counts as syncing from the start until the sync, with the
  /// sign-ins it takes, has ended, so it cannot be started twice; what it tells
  /// comes after, and only when there is something to tell.
  ///
  /// The user may leave the page meanwhile, so all this needs of the page is
  /// taken before the first wait, and what is told is shown over the root
  /// navigator, which outlives the page.
  ///
  /// A library that says it is not signed in signs in first, and a sync that
  /// finds its sign-in rejected signs in again and runs once more. A sign-in
  /// that needs the user tells them why itself, so the sync then ends without
  /// a word; one that failed for another reason, as without a network, is told
  /// and the sync is not asked for. A sync that failed, or left items out,
  /// shows why. One that ended shows only what it could not make the same on
  /// Apple Music, if anything.
  Future<void> _syncAppleMusicLibrary(String recordId) async {
    final libraryManager = context.read<LibraryManagerProvider>();
    final device = context.read<DeviceSignIns>();
    final registry = context.read<LibraryRegistryProvider>();
    final s = S.of(context);
    final dialogContext = Navigator.of(context, rootNavigator: true).context;
    _AppleMusicSyncNotice? notice;
    await libraryManager.runAppleMusicSync(recordId, () async {
      notice = await _runAppleMusicSync(
        libraryManager,
        device,
        registry,
        s,
        dialogContext,
        recordId,
      );
    });
    final told = notice;
    if (told == null || !dialogContext.mounted) return;
    if (told.failure case final failure?) {
      await showRequestFailureDialog(dialogContext, failure);
    } else if (told.error) {
      await showErrorDialog(
        context: dialogContext,
        title: told.title,
        errorMessage: told.message,
        technicalDetails: told.details,
      );
    } else {
      await showInformationDialog(
        context: dialogContext,
        title: told.title,
        subtitle: told.message,
      );
    }
  }

  /// Signs the Apple Music library of [recordId] in when it needs it and syncs
  /// it, and answers what to tell of it, if anything.
  Future<_AppleMusicSyncNotice?> _runAppleMusicSync(
    LibraryManagerProvider libraryManager,
    DeviceSignIns device,
    LibraryRegistryProvider registry,
    AppLocalizations s,
    BuildContext dialogContext,
    String recordId,
  ) async {
    final signedIn = registry.records
        .where((record) => record.recordId == recordId)
        .firstOrNull
        ?.signedIn;
    if (signedIn == false) {
      final (signedIn, notice) = await _signInAppleMusicLibrary(
        device,
        s,
        dialogContext,
        recordId,
      );
      if (!signedIn) return notice;
    }
    if (!dialogContext.mounted) return null;

    SyncAppleMusicLibraryResponse response;
    try {
      response = await libraryManager.syncAppleMusicLibrary(recordId);
      if (!dialogContext.mounted) return null;
      if (response.failure == AppleMusicSyncFailure.signInRequired &&
          device.canSignIn(recordId)) {
        final (signedIn, notice) = await _signInAppleMusicLibrary(
          device,
          s,
          dialogContext,
          recordId,
        );
        if (!signedIn) return notice;
        if (!dialogContext.mounted) return null;
        response = await libraryManager.syncAppleMusicLibrary(recordId);
      }
    } on RequestFailure catch (failure) {
      return _AppleMusicSyncNotice.requestFailure(failure);
    } catch (error) {
      return _AppleMusicSyncNotice.error(s.syncNow, requestErrorText(s, error));
    }
    final details = appleMusicSyncDetails(response);
    if (response.failure case final failure?) {
      return _AppleMusicSyncNotice.error(
        s.syncNow,
        appleMusicSyncFailureMessage(s, failure),
        details: details,
      );
    }
    final report = appleMusicSyncReport(s, response.summary);
    if (report == null) return null;
    // Items that were not synced are an error, with why each was not.
    if (response.summary.failedItems > 0) {
      return _AppleMusicSyncNotice.error(
        s.appleMusicSyncFinished,
        report,
        details: details,
      );
    }
    return _AppleMusicSyncNotice(s.appleMusicSyncFinished, report);
  }

  /// Signs the Apple Music library of [recordId] in on this device, and answers
  /// whether its sync can go on, with what to tell when it cannot. A device
  /// that cannot sign it in leaves the sync to say what it finds. A sign-in
  /// only the user can mend is told by the sign-in's own dialog, which can
  /// retry it; any other failure, as without a network, is to be told, as the
  /// sync cannot work without the sign-in.
  Future<(bool, _AppleMusicSyncNotice?)> _signInAppleMusicLibrary(
    DeviceSignIns device,
    AppLocalizations s,
    BuildContext dialogContext,
    String recordId,
  ) async {
    if (!device.canSignIn(recordId)) return (true, null);
    _AppleMusicSyncNotice? notice;
    final signedIn = await device.shared(recordId, () async {
      final failure = await device.signIn(recordId);
      if (failure == null) return true;
      if (!dialogContext.mounted) return false;
      if (failure.userMustAct) {
        return showDeviceSignInFailure(
          dialogContext,
          device,
          recordId,
          failure,
        );
      }
      final method = device.methodOf(recordId);
      notice = _AppleMusicSyncNotice.error(
        s.syncNow,
        method == null
            ? requestErrorText(s, failure)
            : method.message(s, failure),
      );
      return false;
    });
    return (signedIn, notice);
  }

  /// Saves whether the Apple Music library of [recordId], whose record says
  /// [recorded], syncs Rune's mixes, and tells here when that fails, as while
  /// the library waits to be told whose its records are.
  Future<void> _setAppleMusicSyncMixes(
    String recordId,
    bool enabled,
    bool? recorded,
  ) async {
    try {
      await context.read<LibraryManagerProvider>().setAppleMusicSyncMixes(
        recordId,
        enabled,
        recorded: recorded,
      );
    } catch (error) {
      if (!mounted) return;
      await showErrorDialog(
        context: context,
        title: S.of(context).appleMusicSyncMixes,
        errorMessage: requestErrorText(S.of(context), error),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final registry = Provider.of<LibraryRegistryProvider>(context);
    final allRecords = registry.records.reversed
        .where(
          (record) => switch (record.kind) {
            LibraryRecordKindSummaryLocal() ||
            LibraryRecordKindSummaryReplica() ||
            LibraryRecordKindSummarySubsonic() ||
            LibraryRecordKindSummaryOpenDal() ||
            LibraryRecordKindSummaryAppleMusic() ||
            LibraryRecordKindSummaryRunePeerService() => true,
            _ => false,
          },
        )
        .toList();
    final invalidRecords = registry.invalidRecords.reversed.toList();
    final libraryManager = Provider.of<LibraryManagerProvider>(
      context,
      listen: false,
    );

    final s = S.of(context);
    final aliases = {
      for (final user in Provider.of<BroadcastProvider>(context).users)
        if (user.status == ClientStatus.approved)
          user.fingerprint: user.alias,
    };

    final libraryItems = <Widget>[
      for (final record in allRecords)
        _buildValidLibraryItem(
          context: context,
          registry: registry,
          libraryManager: libraryManager,
          record: record,
          aliases: aliases,
        ),
      for (final record in invalidRecords)
        _buildInvalidLibraryItem(
          context: context,
          registry: registry,
          record: record,
        ),
    ];

    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsScrollView(
          children: [
            SettingsGroup(
              title: s.library,
              children: [
                SettingsActionBlock(
                  title: s.addLibrary,
                  subtitle: s.addLibrarySubtitle,
                  buttonLabel: s.addLibrary,
                  onPressed: () =>
                      showAddLibraryGuide(context, navigateIfFailed: true),
                ),
                SettingsActionBlock(
                  title: s.factoryReset,
                  subtitle: s.factoryResetSubtitle,
                  buttonLabel: s.resetLibrary,
                  onPressed: () async {
                    final result = await showResetLibraryDialog(context);

                    if (!context.mounted) return;
                    if (result != true) return;

                    try {
                      await widget.onResetOnlineLyrics();
                    } catch (error) {
                      if (!context.mounted) return;
                      await showErrorDialog(
                        context: context,
                        title: S.of(context).onlineLyrics,
                        errorMessage: requestErrorText(S.of(context), error),
                      );
                      return;
                    }
                    for (final record in registry.records.toList()) {
                      await registry.remove(
                        record.recordId,
                        deleteDeviceData: true,
                      );
                    }
                    $$replace("/");
                  },
                ),
                if (syncSettings case final settings?
                    when allRecords.any((record) => record.shareSync))
                  SettingsBoxToggle(
                    title: s.autoShareSync,
                    subtitle: s.autoShareSyncDescription,
                    value: settings.autoShareSync,
                    // Two saves in flight could finish out of order and
                    // leave the earlier value shown.
                    onChanged: savingAutoShareSync ? null : _setAutoShareSync,
                  ),
              ],
            ),
            if (libraryItems.isNotEmpty)
              SettingsGroup(
                title: s.deviceLibraries,
                children: libraryItems,
              ),
          ],
        ),
      ),
    );
  }

  Widget _buildInvalidLibraryItem({
    required BuildContext context,
    required LibraryRegistryProvider registry,
    required InvalidLibraryRecordSummary record,
  }) {
    final isSelected = record.recordId == selectedItem;
    final icon = switch (record.kind) {
      LibraryRecordKindSummaryLocal() => Symbols.folder,
      LibraryRecordKindSummaryReplica() => Symbols.cloud_sync,
      LibraryRecordKindSummaryRemoteControl() => Symbols.devices,
      LibraryRecordKindSummarySubsonic() => Symbols.folder,
      _ => Symbols.folder,
    };
    return ListTile.selectable(
      title: SettingsTileTitle(
        icon: icon,
        badgeContent: Icon(
          Symbols.block,
          size: 12,
          color: Colors.white,
        ),
        badgeColor: Colors.red,
        title: record.alias,
        subtitle: S.of(context).invalidLibrarySettingsSubtitle,
        showActions: isSelected,
        actionsBuilder: (context) => Wrap(
          spacing: 12,
          runSpacing: 8,
          children: [
            Button(
              onPressed: () async {
                try {
                  await registry.remove(record.recordId);
                } catch (error) {
                  if (!context.mounted) return;
                  final s = S.of(context);
                  await showErrorDialog(
                    context: context,
                    title: s.unknownError,
                    errorMessage: libraryFailureMessage(s, error),
                    technicalDetails: libraryFailureDetails(s, error),
                  );
                }
              },
              child: Text(S.of(context).removeLibrary),
            ),
          ],
        ),
      ),
      selected: isSelected,
      onSelectionChange: (selected) => setState(
        () => selectedItem = selected ? record.recordId : '',
      ),
    );
  }

  Widget _buildValidLibraryItem({
    required BuildContext context,
    required LibraryRegistryProvider registry,
    required LibraryManagerProvider libraryManager,
    required LibraryRecordSummary record,
    required Map<String, String> aliases,
  }) {
    final itemPath = switch (record.kind) {
      LibraryRecordKindSummaryLocal(:final path) => path,
      _ => '',
    };
    final row = switch (record.kind) {
      // A Subsonic library keeps no catalog on this
      // device, so no local library belongs to its row.
      LibraryRecordKindSummarySubsonic(:final endpoint) =>
        LibraryRowState(null, endpoint),
      // A WebDAV or S3 library has no folder on this
      // device, so its local library cannot be found by
      // path.
      LibraryRecordKindSummaryOpenDal(:final endpoint) =>
        LibraryRowState(null, endpoint),
      // An Apple Music library keeps no catalog on this
      // device either. Its row says where it plays.
      LibraryRecordKindSummaryAppleMusic() => LibraryRowState(
        null,
        appleMusicSubtitleText(S.of(context)),
      ),
      LibraryRecordKindSummaryRunePeerService(
        :final ownerAlias,
        :final ownerFingerprint,
      ) =>
        LibraryRowState(
          null,
          ownerAlias ??
              aliases[ownerFingerprint] ??
              S.of(context).runeDevice,
        ),
      _ => libraryRowState(
        itemPath,
        registeredLibraries,
        aliases,
        S.of(context).libraryFromDevice,
        S.of(context).readOnly,
        describePath: (path) => describeLibraryPath(S.of(context), path),
      ),
    };
    final owner = row.library?.ownerFingerprint;
    final shared = owner != null && owner.isNotEmpty;
    final isCurrentLibrary = record.recordId == registry.openRecordId;
    final isSelectedLibrary = record.recordId == selectedItem;

    final scanProgress = libraryManager.getScanTaskProgress(record.recordId);
    final analyzeProgress = libraryManager.getAnalyzeTaskProgress(
      record.recordId,
    );

    final scanWorking = scanProgress?.status == TaskStatus.working;
    final analyzeWorking = analyzeProgress?.status == TaskStatus.working;

    final initializing =
        (scanProgress?.initialize ?? false) ||
        (analyzeProgress?.isInitializeTask ?? false);

    final fileName = switch (record.kind) {
      LibraryRecordKindSummaryReplica() ||
      LibraryRecordKindSummarySubsonic() ||
      LibraryRecordKindSummaryOpenDal() ||
      LibraryRecordKindSummaryAppleMusic() ||
      LibraryRecordKindSummaryRunePeerService() => record.alias,
      _ => localFolderName(itemPath),
    };

    void Function()? whileWorking(void Function() x) {
      return isCurrentLibrary ||
              (initializing && (scanWorking || analyzeWorking))
          ? null
          : x;
    }

    final subtitle = row.subtitle;

    return ListTile.selectable(
      title: SettingsTileTitle(
        icon: switch (record.kind) {
          LibraryRecordKindSummarySubsonic() ||
          LibraryRecordKindSummaryAppleMusic() ||
          LibraryRecordKindSummaryRunePeerService() => Symbols.music_note,
          LibraryRecordKindSummaryOpenDal() => Symbols.cloud,
          _ when shared => Symbols.cloud_sync,
          _ => Symbols.folder,
        },
        title: shared ? row.library!.alias : fileName,
        subtitle: subtitle,
        showActions: isSelectedLibrary,
        actionsBuilder: (context) => Wrap(
          spacing: 12,
          runSpacing: 8,
          children: [
            Button(
              onPressed: whileWorking(() async {
                try {
                  // A sign-in the user was told about
                  // and closed leaves them here.
                  if (!await openLibraryWithSignIn(
                    context,
                    registry,
                    record.recordId,
                  )) {
                    return;
                  }
                } catch (error) {
                  if (!context.mounted) return;
                  final s = S.of(context);
                  await showFailedToInitializeLibrary(
                    context,
                    libraryFailureMessage(s, error),
                    technicalDetails: libraryFailureDetails(s, error),
                  );
                  $$replace('/');
                  return;
                }

                if (!context.mounted) return;
                $push('/library');
              }),
              child: Text(S.of(context).switchTo),
            ),
            Button(
              onPressed: (initializing && (scanWorking || analyzeWorking))
                  ? null
                  : () async {
                      // Removing the open library closes it, so leave the
                      // library pages as Factory Reset does.
                      final wasOpen = isCurrentLibrary;
                      try {
                        await registry.remove(record.recordId);
                        if (wasOpen) $$replace("/");
                      } catch (error) {
                        if (!context.mounted) return;
                        final s = S.of(context);
                        await showErrorDialog(
                          context: context,
                          title: s.unknownError,
                          errorMessage: libraryFailureMessage(s, error),
                          technicalDetails: libraryFailureDetails(s, error),
                        );
                      }
                    },
              child: Text(S.of(context).removeLibrary),
            ),
            if (record.kind case LibraryRecordKindSummaryReplica(
              :final libraryId,
            ))
              PeerSyncButton(libraryId: libraryId),
            if (record case LibraryRecordSummary(
              shareSync: true,
              kind: LibraryRecordKindSummaryOpenDal(:final libraryId),
            ))
              ShareSyncButton(
                libraryId: libraryId,
                onPressed: () => _syncShareLibrary(libraryId),
              ),
            if (record.kind is LibraryRecordKindSummaryAppleMusic) ...[
              AppleMusicSyncButton(
                libraryId: record.recordId,
                onPressed: () => _confirmAppleMusicSync(record),
              ),
            ],
            if (isCurrentLibrary) ...[
              const ScanLibraryButton(),
              const AnalyzeLibraryButton(),
              const DeduplicateLibraryButton(),
            ],
          ],
        ),
      ),
      selected: isSelectedLibrary,
      onSelectionChange: (v) => setState(() => selectedItem = record.recordId),
    );
  }
}

/// What a sync of an Apple Music library tells once it ended: why it failed,
/// or what it could not make the same on both sides.
class _AppleMusicSyncNotice {
  const _AppleMusicSyncNotice(this.title, this.message)
    : error = false,
      details = null,
      failure = null;

  const _AppleMusicSyncNotice.error(this.title, this.message, {this.details})
    : error = true,
      failure = null;

  /// A request the hub failed, which its own dialog tells.
  _AppleMusicSyncNotice.requestFailure(RequestFailure this.failure)
    : title = '',
      message = '',
      error = true,
      details = null;

  final String title;
  final String message;
  final bool error;

  /// The technical reason, shown on request.
  final String? details;
  final RequestFailure? failure;
}
