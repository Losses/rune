import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../l10n/app_localizations.dart';
import '../../../providers/broadcast.dart';
import '../../../providers/library_manager.dart';
import '../../../providers/library_registry.dart';
import '../../../providers/local_folder_picker.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/api/testlibrary_initialized.dart';
import '../../../utils/api/library_registry.dart';
import '../../../utils/add_library_flows.dart';
import '../../../utils/apple_music_sign_in.dart';
import '../../../utils/device_sign_in.dart';
import '../../../utils/dialogs/failed_to_initialize_library.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/dialogs/subsonic/subsonic_relogin_dialog.dart';
import '../../../utils/hosted_player/apple_music_host.dart';
import '../../../utils/hosted_player/hosted_player.dart';
import '../../../utils/l10n.dart';
import '../../../utils/library_ui/library_ui_state.dart';
import '../../../utils/platform.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/directional_input/directional_focus.dart';
import '../../../widgets/no_shortcuts.dart';
import '../../../widgets/subtitle_button.dart';
import '../../../widgets/settings/settings_tile_title.dart';
import '../../../screens/settings_neighbors/utils/show_add_remote_device_dialog.dart';
import '../../../screens/settings_server/widgets/peer_libraries_dialog.dart';

enum AddLibrarySource {
  localFolder,
  runeDevice,
  webDav,
  s3,
  subsonic,
  appleMusic,
}

class AddLibraryGuideDependencies {
  const AddLibraryGuideDependencies({
    this.searchNeighbors,
    this.addNeighborManually,
    this.pairedDevices,
    this.loadLibraries,
    this.addLibrary,
    this.registerControl,
    this.registerOpenDal,
    this.detectOpenDal,
    this.openRecord,
    this.scanLibrary,
    this.trackPeerInitialSync,
    this.pickLocalFolder,
    this.testLocalLibrary,
    this.registerLocal,
    this.registerSubsonic,
    this.hosts,
  });

  final Future<void> Function(BuildContext)? searchNeighbors;
  final Future<bool?> Function(BuildContext)? addNeighborManually;
  final List<ClientSummary>? pairedDevices;
  final PeerLibrariesLoader? loadLibraries;
  final PeerLibraryAdder? addLibrary;
  final Future<RegisterLibraryResponse> Function(String, String)?
  registerControl;
  final Future<RegisterLibraryResponse> Function(
    OpenDalLibraryService,
    String,
    ShareDataChoice,
  )?
  registerOpenDal;
  final Future<DetectOpenDalShareDataResponse> Function(OpenDalLibraryService)?
  detectOpenDal;
  final Future<void> Function(String)? openRecord;
  final Future<void> Function(String)? scanLibrary;
  final Future<void> Function(
    String recordId,
    String libraryId,
    String ownerFingerprint,
  )?
  trackPeerInitialSync;
  final Future<String?> Function(BuildContext context)? pickLocalFolder;
  final Future<bool> Function(String)? testLocalLibrary;
  final Future<RegisterLibraryResponse> Function(
    String,
    String,
    LibraryInitializeMode?,
  )?
  registerLocal;
  final Future<RegisterLibraryResponse> Function(
    RegisterSubsonicLibraryRequest,
  )?
  registerSubsonic;

  /// The platform hosts to sign in with. The ones this platform provides by
  /// default.
  final Map<String, HostedPlayerHost>? hosts;
}

Future<void> showAddLibraryGuide(
  BuildContext context, {
  bool navigateIfFailed = false,
  AddLibraryGuideDependencies dependencies =
      const AddLibraryGuideDependencies(),
}) async {
  final back = _GuideBack();
  await $showModal<AddLibrarySource>(
    context,
    (context, $close) => _AddLibraryGuideDialog(
      $close: $close,
      back: back,
      dependencies: dependencies,
      navigateIfFailed: navigateIfFailed,
    ),
    // With a remote, Back leaves a step for the one before it, and the guide
    // only from its first step.
    onBack: () => usesDirectionalInput && back.stepBack(),
  );
}

/// Lets the Back of a remote reach the guide, which is built after the dialog
/// is asked for.
class _GuideBack {
  bool Function()? _stepBack;

  /// Goes back one step. Returns false when there is none to go back to.
  bool stepBack() => _stepBack?.call() ?? false;
}

class _AddLibraryGuideDialog extends StatefulWidget {
  const _AddLibraryGuideDialog({
    required this.$close,
    required this.back,
    required this.dependencies,
    required this.navigateIfFailed,
  });

  final void Function(AddLibrarySource?) $close;
  final _GuideBack back;
  final AddLibraryGuideDependencies dependencies;
  final bool navigateIfFailed;

  @override
  State<_AddLibraryGuideDialog> createState() => _AddLibraryGuideDialogState();
}

class _AddLibraryGuideDialogState extends State<_AddLibraryGuideDialog> {
  AddLibrarySource? _selected;
  ClientSummary? _device;
  int _step = 1;
  ListPeerLibrariesResponse? _libraries;
  RequestFailure? _librariesFailure;
  bool? _canControl;
  String? _selectedChoice;
  String? _selectedLibraryId;
  String? _localPath;
  Set<SubsonicOpenModeMessage> _subsonicAllowed = {};
  bool _loading = false;

  /// Whether a registration that was confirmed is still under way. Nothing
  /// else is submitted meanwhile.
  bool _submitting = false;
  bool _addingAppleMusic = false;

  /// Counts the choices that make what was asked for before them stale: a
  /// source or a device that is chosen, a step that is gone back from, and
  /// the end of the guide. A reply is acted on only when this is still what
  /// it was when the request was sent, see [_isStale].
  int _generation = 0;

  /// Whether the user pressed a direction since the step shown now was
  /// entered, or since the row that was pressed last became busy. The focus
  /// is moved to what turns up later only while this is false.
  bool _userMovedFocus = false;
  final _openDalForm = _OpenDalFormController();
  final _busy = <String>{};
  final _contentKey = GlobalKey(debugLabel: 'Add library step');

  /// The focus of each row a remote has chosen from, by what the row stands
  /// for, so that going back a step returns to the row that was chosen.
  final _rowFocus = <String, FocusNode>{};

  @override
  void initState() {
    super.initState();
    widget.back._stepBack = _stepBack;
  }

  @override
  void dispose() {
    widget.back._stepBack = null;
    _generation += 1;
    for (final node in _rowFocus.values) {
      node.dispose();
    }
    _openDalForm.dispose();
    super.dispose();
  }

  /// The focus node of the row [key] stands for. Rows only need one with a
  /// remote.
  FocusNode? _focusOf(String key) => usesDirectionalInput
      ? _rowFocus.putIfAbsent(key, () => FocusNode(debugLabel: key))
      : null;

  static String _sourceKey(AddLibrarySource source) => 'source:${source.name}';

  static String _choiceKey(String choice) => 'choice:$choice';

  static String _libraryKey(String libraryId) => 'library:$libraryId';

  /// Whether a reply to what was asked for at [generation] is no longer
  /// wanted, because of something that was chosen since. It is checked along
  /// with `mounted` after every wait.
  bool _isStale(int generation) => generation != _generation;

  /// Gives up on every request that is under way. Their replies are dropped,
  /// so what they kept busy is free again now.
  void _abandonRequests() {
    _generation += 1;
    _loading = false;
    _submitting = false;
    _addingAppleMusic = false;
    _busy.clear();
  }

  /// Makes [source] the chosen one. What was asked of another source is no
  /// longer wanted.
  void _selectSource(AddLibrarySource? source) {
    if (source == _selected) return;
    setState(() {
      _abandonRequests();
      _selected = source;
    });
  }

  /// Goes back one step, keeping what was typed and chosen. Returns false on
  /// the first step, which has none before it.
  bool _stepBack() {
    if (_step <= 1) return false;
    setState(() {
      _abandonRequests();
      _userMovedFocus = false;
      _step = switch (_step) {
        4 when _selected == AddLibrarySource.subsonic => 2,
        5 => 1,
        6 => 2,
        _ => _step - 1,
      };
      if (_step == 2) _selectedLibraryId = null;
    });
    _focusChosenRow();
    return true;
  }

  /// With a remote, returns the focus to the row that led on from the step
  /// shown now.
  void _focusChosenRow() {
    if (!usesDirectionalInput) return;
    final source = _selected;
    final device = _device;
    final libraryId = _selectedLibraryId;
    final key = switch (_step) {
      1 when source != null => _sourceKey(source),
      2 when source == AddLibrarySource.runeDevice && device != null =>
        _choiceKey('device:${device.fingerprint}'),
      3 when libraryId != null => _libraryKey(libraryId),
      _ => null,
    };
    if (key == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final node = _rowFocus[key];
      if (node == null || !(node.context?.mounted ?? false)) return;
      focusWithoutKeyboard(node);
    });
  }

  /// With a remote, starts the step shown now on its first control. The row
  /// that led here is gone, and the focus would otherwise go to whatever is
  /// nearest to where it was.
  void _focusStepStart() {
    if (!usesDirectionalInput) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final content = _contentKey.currentContext;
      if (!mounted || content is! Element) return;
      final first = firstFocusUnder(context, content);
      if (first != null) focusWithoutKeyboard(first);
    });
  }

  /// With a remote, moves the focus to the row [key] stands for once it can
  /// take it again, unless the user has moved the focus meanwhile.
  void _focusRowUnlessMoved(String key) {
    if (!usesDirectionalInput || _userMovedFocus) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final node = _rowFocus[key];
      if (!mounted || node == null || !(node.context?.mounted ?? false)) return;
      focusWithoutKeyboard(node);
    });
  }

  /// Notes a direction that reaches the guide, which is one the user moved
  /// the focus with. The key is left for whoever moves the focus.
  KeyEventResult _noteDirection(FocusNode node, KeyEvent event) {
    if (event is! KeyUpEvent && _directionKeys.contains(event.logicalKey)) {
      _userMovedFocus = true;
    }
    return KeyEventResult.ignored;
  }

  static final _directionKeys = <LogicalKeyboardKey>{
    LogicalKeyboardKey.arrowUp,
    LogicalKeyboardKey.arrowDown,
    LogicalKeyboardKey.arrowLeft,
    LogicalKeyboardKey.arrowRight,
  };

  /// Shows [step], which follows from the one shown now.
  void _advanceTo(int step, [VoidCallback? change]) {
    setState(() {
      _step = step;
      _userMovedFocus = false;
      change?.call();
    });
    _focusStepStart();
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return PopScope(
      // A Back that no key handler took arrives as a pop of the route.
      canPop: !usesDirectionalInput || _step == 1,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _stepBack();
      },
      child: NoShortcuts(
        usesDirectionalInput
            ? Focus(
                canRequestFocus: false,
                skipTraversal: true,
                includeSemantics: false,
                onKeyEvent: _noteDirection,
                child: _dialog(s),
              )
            : _dialog(s),
      ),
    );
  }

  Widget _dialog(AppLocalizations s) {
    return ContentDialog(
      title: Column(children: [SizedBox(height: 8), Text(s.addLibrary)]),
      content: SingleChildScrollView(
        key: _contentKey,
        child: switch (_step) {
          1 => _sourceContent(s),
          2 =>
            _selected == AddLibrarySource.subsonic
                ? _subsonicContent(s)
                : _selected == AddLibrarySource.webDav
                ? _webDavContent(s)
                : _selected == AddLibrarySource.s3
                ? _s3Content(s)
                : _deviceContent(s),
          3 => _libraryContent(s),
          4 =>
            _selected == AddLibrarySource.subsonic
                ? _subsonicModesContent(s)
                : _deviceUsageContent(s),
          5 => _localModeContent(s),
          6 => _shareModeContent(s),
          _ => const SizedBox.shrink(),
        },
      ),
      actions: [
        if (_step > 1) Button(onPressed: _stepBack, child: Text(s.back)),
        Button(onPressed: () => widget.$close(null), child: Text(s.cancel)),
        if (_step == 2 &&
            (_selected == AddLibrarySource.subsonic ||
                _selected == AddLibrarySource.webDav ||
                _selected == AddLibrarySource.s3))
          Button(
            onPressed: _canSubmitOpenDal && !_submitting
                ? _registerOpenDal
                : null,
            child: Text(s.confirm),
          ),
      ],
    );
  }

  Widget _sourceContent(AppLocalizations s) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      // Apple TV has no folder for the user to pick.
      if (!isTvOS)
        _sourceRow(
          AddLibrarySource.localFolder,
          Symbols.folder,
          s.localFolder,
          s.localFolderSubtitle,
        ),
      _sourceRow(
        AddLibrarySource.runeDevice,
        Symbols.devices,
        s.runeDevice,
        s.runeDeviceSubtitle,
      ),
      _sourceRow(
        AddLibrarySource.webDav,
        Symbols.cloud_sync,
        s.webDav,
        s.webDavSubtitle,
      ),
      _sourceRow(AddLibrarySource.s3, Symbols.cloud_sync, s.s3, s.s3Subtitle),
      _sourceRow(
        AddLibrarySource.subsonic,
        Symbols.music_note,
        s.subsonic,
        s.subsonicSubtitle,
      ),
      if (_appleMusicHost != null)
        _sourceRow(
          AddLibrarySource.appleMusic,
          Symbols.music_note,
          s.appleMusic,
          appleMusicSubtitleText(s),
        ),
    ],
  );

  bool get _canSubmitOpenDal {
    final fields = _selected == AddLibrarySource.webDav
        ? [
            _openDalForm.server,
            _openDalForm.folder,
            _openDalForm.username,
            _openDalForm.password,
          ]
        : _selected == AddLibrarySource.subsonic
        ? [_openDalForm.server, _openDalForm.username, _openDalForm.password]
        : [
            _openDalForm.server,
            _openDalForm.bucket,
            _openDalForm.region,
            _openDalForm.folder,
            _openDalForm.accessKeyId,
            _openDalForm.secretAccessKey,
          ];
    return fields.every((value) => value.trim().isNotEmpty);
  }

  Widget _webDavContent(AppLocalizations s) => _openDalFormContent(
    fields: [
      (s.server, _openDalForm.serverController),
      (s.folder, _openDalForm.folderController),
      (s.username, _openDalForm.usernameController),
      (s.password, _openDalForm.passwordController),
    ],
    passwordFields: {_openDalForm.passwordController},
  );

  Widget _s3Content(AppLocalizations s) => _openDalFormContent(
    fields: [
      (s.server, _openDalForm.serverController),
      (s.bucket, _openDalForm.bucketController),
      (s.region, _openDalForm.regionController),
      (s.folder, _openDalForm.folderController),
      (s.accessKeyId, _openDalForm.accessKeyIdController),
      (s.secretAccessKey, _openDalForm.secretAccessKeyController),
    ],
    passwordFields: {_openDalForm.secretAccessKeyController},
  );

  Widget _subsonicContent(AppLocalizations s) => _openDalFormContent(
    fields: [
      (s.server, _openDalForm.serverController),
      (s.username, _openDalForm.usernameController),
      (s.password, _openDalForm.passwordController),
    ],
    passwordFields: {_openDalForm.passwordController},
  );

  /// The Library Setup choice, laid out as in `SelectLibraryModeDialog`.
  Widget _localModeContent(AppLocalizations s) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(s.libraryMode),
      const SizedBox(height: 8),
      Text(s.libraryModeSubtitle, style: const TextStyle(height: 1.4)),
      const SizedBox(height: 12),
      SubtitleButton(
        onPressed: () => _registerLocalFolder(LibraryInitializeMode.portable),
        title: s.portableMode,
        subtitle: s.portableModeSubtitle,
      ),
      const SizedBox(height: 8),
      SubtitleButton(
        onPressed: () => _registerLocalFolder(LibraryInitializeMode.redirected),
        title: s.localMode,
        subtitle: s.localModeSubtitle,
      ),
    ],
  );

  Widget _shareModeContent(AppLocalizations s) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(s.libraryMode),
      const SizedBox(height: 8),
      Text(s.shareLibraryModeSubtitle, style: const TextStyle(height: 1.4)),
      const SizedBox(height: 12),
      SubtitleButton(
        onPressed: () => _registerOpenDal(ShareDataChoice.keepInShare),
        title: s.keepIndexInShare,
        subtitle: s.keepIndexInShareSubtitle,
      ),
      const SizedBox(height: 8),
      SubtitleButton(
        onPressed: () => _registerOpenDal(ShareDataChoice.thisDeviceOnly),
        title: s.keepIndexOnThisDevice,
        subtitle: s.localModeSubtitle,
      ),
    ],
  );

  Widget _deviceUsageContent(AppLocalizations s) {
    final libraries = _libraries?.libraries ?? const <PeerLibrary>[];
    PeerLibrary? library;
    for (final item in libraries) {
      if (item.libraryId == _selectedLibraryId) library = item;
    }
    final selectedLibrary = library;
    if (selectedLibrary == null) return Text(s.noSharedLibraries);
    final canSync = selectedLibrary.sync != DeviceSyncLevel.none;
    final canControl = _canControl == true;
    final isBusy = _busy.contains(selectedLibrary.libraryId);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(s.howDoYouWantToUseIt),
        const SizedBox(height: 12),
        _choiceRow(
          'device:sync',
          Symbols.download,
          s.syncToThisDevice,
          canSync ? '' : s.libraryNotShared,
          canSync && !isBusy ? () => _sync(selectedLibrary) : null,
        ),
        _choiceRow(
          'device:control',
          Symbols.play_arrow,
          s.controlPlayback,
          canControl ? '' : s.controlPermissionRequired,
          canControl && !isBusy ? _control : null,
        ),
      ],
    );
  }

  Widget _subsonicModesContent(AppLocalizations s) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Text(s.howDoYouWantToUseIt),
      const SizedBox(height: 12),
      _choiceRow(
        'subsonic:play',
        Symbols.play_arrow,
        s.playOnThisDevice,
        _subsonicAllowed.contains(SubsonicOpenModeMessage.playOnThisDevice)
            ? ''
            : s.capabilityAccountRoleMissing,
        _subsonicAllowed.contains(SubsonicOpenModeMessage.playOnThisDevice)
            ? () => _registerSubsonic(SubsonicOpenModeMessage.playOnThisDevice)
            : null,
      ),
      _choiceRow(
        'subsonic:control',
        Symbols.cast,
        s.controlServerPlayer,
        _subsonicAllowed.contains(SubsonicOpenModeMessage.remoteControl)
            ? ''
            : s.capabilityAccountRoleMissing,
        _subsonicAllowed.contains(SubsonicOpenModeMessage.remoteControl)
            ? () => _registerSubsonic(SubsonicOpenModeMessage.remoteControl)
            : null,
      ),
    ],
  );

  Future<void> _chooseLocalFolder() async {
    final generation = _generation;
    final permitted = await requestAndroidPermission();
    if (!permitted || !mounted || _isStale(generation)) return;
    try {
      final path =
          await (widget.dependencies.pickLocalFolder ??
              Provider.of<LocalFolderPickerProvider>(
                context,
                listen: false,
              ).pickDirectory)(context);
      if (!mounted || _isStale(generation) || path == null) return;
      final initialized =
          await (widget.dependencies.testLocalLibrary ??
              testLibraryInitialized)(path);
      if (!mounted || _isStale(generation)) return;
      _localPath = path;
      if (initialized) {
        await _registerLocalFolder(null, scanAfterOpen: false);
      } else {
        _advanceTo(5, () => _selectedChoice = null);
      }
    } on RequestFailure catch (failure) {
      if (mounted && !_isStale(generation)) {
        final s = S.of(context);
        final summary = requestFailureSummary(s, failure);
        final detail = requestFailureDetail(failure);
        await showFailedToInitializeLibrary(
          context,
          summary,
          technicalDetails: detail != null && detail != summary ? detail : null,
        );
      }
    } catch (error) {
      if (mounted && !_isStale(generation)) {
        await showFailedToInitializeLibrary(
          context,
          requestErrorText(S.of(context), error),
        );
      }
    }
  }

  Future<void> _registerLocalFolder(
    LibraryInitializeMode? mode, {
    bool scanAfterOpen = true,
  }) async {
    final path = _localPath;
    if (path == null || _submitting) return;
    final registry = Provider.of<LibraryRegistryProvider>(
      context,
      listen: false,
    );
    final manager = widget.dependencies.scanLibrary == null
        ? Provider.of<LibraryManagerProvider>(context, listen: false)
        : null;
    final alias = path.split('/').where((part) => part.isNotEmpty).last;
    final generation = _generation;
    setState(() => _submitting = true);
    try {
      final response =
          await (widget.dependencies.registerLocal ??
              registry.registerLocalFolder)(path, alias, mode);
      final record = response.record;
      if (record == null) throw StateError('Registration returned no record');
      // The record is kept whatever was chosen meanwhile, and cannot be
      // opened again later without its bookmark.
      await registry.saveFolderBookmark(path);
      if (!mounted || _isStale(generation)) return;
      if (widget.dependencies.openRecord case final openRecord?) {
        await openRecord(record.recordId);
      } else {
        await openLibraryWithSubsonicRelogin(
          context,
          registry,
          record.recordId,
        );
      }
      final scan =
          widget.dependencies.scanLibrary ??
          (recordId) => manager!.scanLibrary(recordId, isInitializeTask: true);
      widget.$close(null);
      _navigateToLibrary(deferRootToScan: scanAfterOpen);
      if (scanAfterOpen) await scan(record.recordId);
    } catch (error) {
      if (mounted && !_isStale(generation)) {
        final s = S.of(context);
        await showFailedToInitializeLibrary(
          context,
          libraryFailureMessage(s, error),
          technicalDetails: libraryFailureDetails(s, error),
        );
        if (widget.navigateIfFailed) $$replace('/');
      }
    } finally {
      if (mounted && !_isStale(generation)) setState(() => _submitting = false);
    }
  }

  Future<void> _registerSubsonic(SubsonicOpenModeMessage? mode) async {
    if (_submitting) return;
    final request = RegisterSubsonicLibraryRequest(
      endpoint: _openDalForm.server.trim(),
      username: _openDalForm.username.trim(),
      password: _openDalForm.password,
      alias:
          Uri.tryParse(_openDalForm.server.trim())?.host ??
          _openDalForm.server.trim(),
      mode: mode,
    );
    final generation = _generation;
    setState(() => _submitting = true);
    try {
      final response =
          await (widget.dependencies.registerSubsonic ??
              (request) => registerSubsonicLibrary(
                request.endpoint,
                request.username,
                request.password,
                request.alias,
                request.mode,
              ))(request);
      if (!mounted || _isStale(generation)) return;
      if (response.outcome case RegisterLibraryOutcomeNeedsSubsonicMode(
        :final allowed,
      )) {
        _advanceTo(4, () {
          _subsonicAllowed = allowed.toSet();
          _selectedChoice = null;
        });
        return;
      }
      final record = response.record;
      if (record == null) throw StateError('Registration returned no record');
      await _openRecord(record.recordId, generation);
    } catch (error) {
      if (!mounted || _isStale(generation)) return;
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.addLibrary,
        errorMessage: libraryFailureMessage(s, error),
        technicalDetails: libraryFailureDetails(s, error),
      );
    } finally {
      if (mounted && !_isStale(generation)) setState(() => _submitting = false);
    }
  }

  /// The host that authorizes Apple Music, on a platform that has it.
  AuthorizingHost? get _appleMusicHost {
    final host =
        (widget.dependencies.hosts ?? platformHosts)[AppleMusicHost.family];
    return host is AuthorizingHost ? host : null;
  }

  /// Authorizes Apple Music on this device and registers its library, or signs
  /// in again the one this device has, then opens it. Nothing is registered
  /// without an authorization.
  Future<void> _addAppleMusic() async {
    final host = _appleMusicHost;
    if (host == null || _addingAppleMusic) return;
    final registry = Provider.of<LibraryRegistryProvider>(
      context,
      listen: false,
    );
    final alias = S.of(context).appleMusic;
    final generation = _generation;
    setState(() => _addingAppleMusic = true);
    try {
      final result = await host.authorize(interactive: true);
      if (!mounted || _isStale(generation)) return;
      final HostAuthorization authorization;
      switch (result) {
        case HostAuthorization():
          authorization = result;
        case HostAuthorizationFailed(:final failure):
          await _appleMusicFailed(
            appleMusicAuthorizationMessage(S.of(context), failure),
          );
          return;
      }
      final RegisterLibraryResponse response;
      try {
        response = await registry.registerServiceLibrary(
          StreamingService.appleMusic,
          alias,
          platformSignIn(authorization),
        );
      } catch (error) {
        if (!mounted || _isStale(generation)) return;
        await _appleMusicFailed(
          appleMusicSignInFailureMessage(S.of(context), error),
        );
        return;
      }
      final record = response.record;
      if (!mounted || _isStale(generation)) return;
      if (record == null) {
        await _appleMusicFailed(S.of(context).unknownError);
        return;
      }
      await _openRecord(record.recordId, generation);
    } finally {
      if (mounted && !_isStale(generation)) {
        setState(() => _addingAppleMusic = false);
      }
    }
  }

  Future<void> _appleMusicFailed(String message) => showErrorDialog(
    context: context,
    title: S.of(context).addLibrary,
    errorMessage: message,
  );

  Widget _openDalFormContent({
    required List<(String, TextEditingController)> fields,
    required Set<TextEditingController> passwordFields,
  }) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      for (var index = 0; index < fields.length; index++) ...[
        if (index > 0) const SizedBox(height: 16),
        InfoLabel(
          label: fields[index].$1,
          child: TextBox(
            controller: fields[index].$2,
            obscureText: passwordFields.contains(fields[index].$2),
            onChanged: (_) => setState(() {}),
          ),
        ),
      ],
    ],
  );

  Future<void> _registerOpenDal([ShareDataChoice? shareDataChoice]) async {
    if (_selected == AddLibrarySource.subsonic) {
      await _registerSubsonic(null);
      return;
    }
    if (_submitting) return;
    // Resolved before any await: opening the record closes the guide.
    final libraryManager = widget.dependencies.scanLibrary == null
        ? Provider.of<LibraryManagerProvider>(context, listen: false)
        : null;
    final folder = _openDalForm.folder.trim();
    final bucket = _openDalForm.bucket.trim();
    final aliasSource = _selected == AddLibrarySource.webDav ? folder : bucket;
    final aliasParts = aliasSource.split('/').where((part) => part.isNotEmpty);
    final alias = aliasParts.isEmpty
        ? _openDalForm.server.trim()
        : aliasParts.last;
    final service = _selected == AddLibrarySource.webDav
        ? OpenDalLibraryServiceWebDav(
            endpoint: _openDalForm.server.trim(),
            root: folder,
            username: _openDalForm.username.trim(),
            password: _openDalForm.password,
          )
        : OpenDalLibraryServiceS3(
            endpoint: _openDalForm.server.trim(),
            bucket: bucket,
            region: _openDalForm.region.trim(),
            root: folder,
            accessKeyId: _openDalForm.accessKeyId.trim(),
            secretAccessKey: _openDalForm.secretAccessKey,
          );
    final generation = _generation;
    setState(() => _submitting = true);
    try {
      if (shareDataChoice == null) {
        final detection =
            await (widget.dependencies.detectOpenDal ?? detectOpenDalShareData)(
              service,
            );
        if (!mounted || _isStale(generation)) return;
        switch (detection.result) {
          case OpenDalShareDataDetectionWritableEmpty():
            _advanceTo(6);
            return;
          case OpenDalShareDataDetectionExistingLibrary():
            // The choice is not used here; registration always joins the library in the share.
            shareDataChoice = ShareDataChoice.thisDeviceOnly;
          case OpenDalShareDataDetectionReadOnly():
            shareDataChoice = ShareDataChoice.thisDeviceOnly;
        }
      }
      final selectedShareDataChoice =
          shareDataChoice ?? ShareDataChoice.thisDeviceOnly;
      final response =
          await (widget.dependencies.registerOpenDal ?? registerOpenDalLibrary)(
            service,
            alias,
            selectedShareDataChoice,
          );
      if (!mounted || _isStale(generation)) return;
      final record = response.record;
      if (record == null) throw StateError('Registration returned no record');
      // Like a new local folder, a new WebDAV or S3 library starts empty and
      // is filled by its first scan.
      final scan =
          widget.dependencies.scanLibrary ??
          (recordId) =>
              libraryManager!.scanLibrary(recordId, isInitializeTask: true);
      if (await _openRecord(
        record.recordId,
        generation,
        deferRootToScan: true,
      )) {
        await scan(record.recordId);
      }
    } catch (error) {
      if (!mounted || _isStale(generation)) return;
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.addLibrary,
        errorMessage: libraryFailureMessage(s, error),
        technicalDetails: libraryFailureDetails(s, error),
      );
    } finally {
      if (mounted && !_isStale(generation)) setState(() => _submitting = false);
    }
  }

  Widget _deviceContent(AppLocalizations s) {
    final users =
        widget.dependencies.pairedDevices ??
        Provider.of<BroadcastProvider>(context).pairedServers;
    final loading =
        widget.dependencies.pairedDevices == null &&
        Provider.of<BroadcastProvider>(context).isLoadingPairedServers;
    final devices = users
        .where((client) => client.status == ClientStatus.approved)
        .toList();
    return ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 420, maxHeight: 420),
      child: ListView(
        shrinkWrap: true,
        children: [
          if (loading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 8),
              child: Center(child: ProgressRing()),
            ),
          for (final device in devices)
            _choiceRow(
              'device:${device.fingerprint}',
              Symbols.devices,
              device.alias,
              device.deviceModel,
              () => _loadDevice(device),
            ),
          _choiceRow(
            'search',
            Symbols.search,
            s.searchNeighbors,
            s.searchNeighborsSubtitle,
            () async {
              await (widget.dependencies.searchNeighbors ??
                  (context) => pairRuneDevice(context))(context);
              if (mounted) {
                Provider.of<BroadcastProvider>(
                  context,
                  listen: false,
                ).fetchPairedServers();
              }
            },
          ),
          _choiceRow(
            'manual',
            Symbols.add,
            s.addNeighborManually,
            s.addNeighborManuallySubtitle,
            () async {
              final paired =
                  await (widget.dependencies.addNeighborManually ??
                      (context) =>
                          showAddRemoteDeviceDialog(true, context))(context);
              if (paired == true && mounted) {
                Provider.of<BroadcastProvider>(
                  context,
                  listen: false,
                ).fetchPairedServers();
              }
            },
          ),
        ],
      ),
    );
  }

  /// With a remote, keeps the focus off [row] when it has nothing to do, as
  /// while it is busy or without the permission it needs. The row still says
  /// why.
  Widget _unlessIdle(Widget row, {required Key key, required bool idle}) =>
      ExcludeFocus(
        key: key,
        excluding: usesDirectionalInput && idle,
        child: row,
      );

  /// A device-step row in the same selectable shape as the source rows. It
  /// has nothing to do when [onConfirm] is null, and [subtitle] says why.
  Widget _choiceRow(
    String key,
    IconData icon,
    String title,
    String subtitle,
    VoidCallback? onConfirm,
  ) {
    final selected = _selectedChoice == key;
    // With a remote, choosing a row is confirming it, so a row with nothing
    // to confirm is not chosen either.
    final choosable = !usesDirectionalInput || onConfirm != null;
    return _unlessIdle(
      // Rows come and go above this one as devices are found. The key keeps
      // the focus on this row when they do.
      key: ValueKey(key),
      idle: onConfirm == null,
      ListTile.selectable(
        focusNode: _focusOf(_choiceKey(key)),
        title: SettingsTileTitle(
          icon: icon,
          title: title,
          subtitle: subtitle,
          showActions: selected && !usesDirectionalInput,
          actionsBuilder: (context) => Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              if (selected)
                Button(
                  onPressed: onConfirm,
                  child: Text(S.of(context).confirm),
                ),
            ],
          ),
        ),
        selected: selected,
        // With a remote, Select on the row is the choice and its
        // confirmation, on a row that was chosen before as well.
        onPressed: usesDirectionalInput
            ? () {
                if (onConfirm == null) return;
                setState(() => _selectedChoice = key);
                onConfirm();
              }
            : null,
        onSelectionChange: (value) {
          if (!choosable) return;
          setState(() => _selectedChoice = value ? key : null);
        },
      ),
    );
  }

  Widget _libraryContent(AppLocalizations s) {
    if (_loading) {
      return const Center(child: ProgressRing());
    }
    final response = _libraries;
    final failure = _librariesFailure;
    final state = response == null && failure == null
        ? null
        : peerLibrariesState(s, response, failure: failure);
    if (state == null || state.status == PeerLibrariesStatus.error) {
      return Text(state?.error ?? s.unknownError);
    }
    if (state.status == PeerLibrariesStatus.empty) {
      return Text(s.noSharedLibraries);
    }
    return ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 420, maxHeight: 420),
      child: ListView.builder(
        shrinkWrap: true,
        itemCount: response!.libraries.length,
        itemBuilder: (context, index) {
          final library = response.libraries[index];
          final selected = _selectedLibraryId == library.libraryId;
          final onConfirm = _busy.contains(library.libraryId)
              ? null
              : library.kind == PeerLibraryKind.remoteService
              ? () => _sync(library)
              : () => _advanceTo(4, () => _selectedChoice = null);
          final choosable = !usesDirectionalInput || onConfirm != null;
          return _unlessIdle(
            key: ValueKey(library.libraryId),
            idle: onConfirm == null,
            PeerLibraryRow(
              library: library,
              selected: selected,
              showActions: selected && !usesDirectionalInput,
              focusNode: _focusOf(_libraryKey(library.libraryId)),
              subtitle: '',
              // With a remote, Select on the row is the choice and its
              // confirmation, on a row that was chosen before as well.
              onPressed: usesDirectionalInput
                  ? () {
                      if (onConfirm == null) return;
                      setState(() => _selectedLibraryId = library.libraryId);
                      onConfirm();
                    }
                  : null,
              onSelectionChange: (_) {
                if (!choosable) return;
                setState(() => _selectedLibraryId = library.libraryId);
              },
              actionsBuilder: (_) => Row(
                mainAxisAlignment: MainAxisAlignment.end,
                children: [
                  if (selected)
                    Button(onPressed: onConfirm, child: Text(s.confirm)),
                ],
              ),
            ),
          );
        },
      ),
    );
  }

  Future<void> _loadDevice(ClientSummary device) async {
    _advanceTo(3, () {
      _abandonRequests();
      _device = device;
      _loading = true;
      _libraries = null;
      _librariesFailure = null;
      _canControl = false;
    });
    final generation = _generation;
    try {
      final response =
          await (widget.dependencies.loadLibraries ?? listPeerLibraries)(
            device.fingerprint,
          );
      if (!mounted || _isStale(generation)) return;
      setState(() {
        _libraries = response;
        _canControl = response.canControl;
        _loading = false;
      });
      // The step was entered with nothing but the buttons of the dialog to
      // focus, and Select on those leaves it.
      if (!_userMovedFocus) _focusStepStart();
    } on RequestFailure catch (failure) {
      if (mounted && !_isStale(generation)) {
        setState(() {
          _librariesFailure = failure;
          _loading = false;
        });
      }
    } catch (_) {
      if (mounted && !_isStale(generation)) setState(() => _loading = false);
    }
  }

  Future<void> _sync(PeerLibrary library) async {
    final device = _device;
    if (device == null || _busy.contains(library.libraryId)) return;
    final generation = _generation;
    final row = _step == 3
        ? _libraryKey(library.libraryId)
        : _choiceKey('device:sync');
    setState(() {
      _busy.add(library.libraryId);
      _userMovedFocus = false;
    });
    // Resolved before any await: opening the record closes the guide.
    final libraryManager = widget.dependencies.trackPeerInitialSync == null
        ? Provider.of<LibraryManagerProvider>(context, listen: false)
        : null;
    try {
      final result = await (widget.dependencies.addLibrary ?? addRemoteLibrary)(
        library,
        device.fingerprint,
      );
      if (!mounted || _isStale(generation)) return;
      // A brand-new replica starts empty: its initial metadata sync is shown
      // full-screen, as a new local library's first scan is. A peer's
      // streaming service is browsed in place and has no initial sync.
      final replica = library.kind != PeerLibraryKind.remoteService;
      if (await _openRecord(
            result.recordId,
            generation,
            deferRootToScan: replica,
          ) &&
          replica) {
        await (widget.dependencies.trackPeerInitialSync ??
            (recordId, libraryId, ownerFingerprint) =>
                libraryManager!.trackPeerInitialSync(
                  recordId,
                  libraryId: libraryId,
                  ownerFingerprint: ownerFingerprint,
                ))(result.recordId, library.libraryId, device.fingerprint);
      }
    } catch (error) {
      if (mounted && !_isStale(generation)) {
        await showErrorDialog(
          context: context,
          title: S.of(context).addLibrary,
          errorMessage: requestErrorText(S.of(context), error),
        );
      }
    } finally {
      if (mounted && !_isStale(generation)) {
        setState(() => _busy.remove(library.libraryId));
        _focusRowUnlessMoved(row);
      }
    }
  }

  Future<void> _control() async {
    final device = _device;
    final libraryId = _selectedLibraryId;
    if (device == null || libraryId == null || _busy.contains(libraryId)) {
      return;
    }
    final generation = _generation;
    setState(() {
      _busy.add(libraryId);
      _userMovedFocus = false;
    });
    try {
      final registry = Provider.of<LibraryRegistryProvider>(
        context,
        listen: false,
      );
      final result =
          await (widget.dependencies.registerControl ??
              registry.registerRemoteControl)(device.fingerprint, device.alias);
      if (!mounted || _isStale(generation)) return;
      final record = result.record;
      if (record != null) await _openRecord(record.recordId, generation);
    } catch (error) {
      if (mounted && !_isStale(generation)) {
        final s = S.of(context);
        await showErrorDialog(
          context: context,
          title: s.addLibrary,
          errorMessage: libraryFailureMessage(s, error),
          technicalDetails: libraryFailureDetails(s, error),
        );
      }
    } finally {
      if (mounted && !_isStale(generation)) {
        setState(() => _busy.remove(libraryId));
        _focusRowUnlessMoved(_choiceKey('device:control'));
      }
    }
  }

  /// Open the new record and leave the guide; false when opening failed and
  /// the failure was shown, unless what was asked for at [generation] is
  /// stale by then.
  ///
  /// A record that did open ends the guide whatever was chosen meanwhile:
  /// the library is shown under it by then.
  Future<bool> _openRecord(
    String recordId,
    int generation, {
    bool deferRootToScan = false,
  }) async {
    final registry = Provider.of<LibraryRegistryProvider>(
      context,
      listen: false,
    );
    try {
      if (widget.dependencies.openRecord case final openRecord?) {
        await openRecord(recordId);
      } else {
        await openLibraryWithSubsonicRelogin(context, registry, recordId);
      }
    } catch (error) {
      if (!mounted || _isStale(generation)) return false;
      final s = S.of(context);
      await showFailedToInitializeLibrary(
        context,
        libraryFailureMessage(s, error),
        technicalDetails: libraryFailureDetails(s, error),
      );
      return false;
    }
    // Return true so callers like _registerOpenDal still run the initial scan
    // for an already-opened record even if the user dismissed the guide.
    if (!mounted) return true;
    widget.$close(null);
    _navigateToLibrary(deferRootToScan: deferRootToScan);
    return true;
  }

  void _navigateToLibrary({bool deferRootToScan = false}) {
    if ($hasLibraryNavigator) {
      $push('/library');
    } else if (!deferRootToScan && $$hasRootNavigator) {
      $$replace('/library');
    }
  }

  /// Goes on from the first step with [source].
  void _confirmSource(AddLibrarySource source) {
    if (source == AddLibrarySource.runeDevice) {
      Provider.of<BroadcastProvider>(
        context,
        listen: false,
      ).fetchPairedServers();
    }
    if (source == AddLibrarySource.runeDevice ||
        source == AddLibrarySource.subsonic ||
        source == AddLibrarySource.webDav ||
        source == AddLibrarySource.s3) {
      _advanceTo(2);
    } else if (source == AddLibrarySource.localFolder) {
      _chooseLocalFolder();
    } else if (source == AddLibrarySource.appleMusic) {
      _addAppleMusic();
    } else {
      widget.$close(source);
    }
  }

  Widget _sourceRow(
    AddLibrarySource source,
    IconData icon,
    String title,
    String subtitle,
  ) {
    final selected = _selected == source;
    final onConfirm = source == AddLibrarySource.appleMusic && _addingAppleMusic
        ? null
        : () => _confirmSource(source);
    return ListTile.selectable(
      focusNode: _focusOf(_sourceKey(source)),
      title: SettingsTileTitle(
        icon: icon,
        title: title,
        subtitle: subtitle,
        showActions: selected && !usesDirectionalInput,
        actionsBuilder: (context) => Row(
          mainAxisAlignment: MainAxisAlignment.end,
          children: [
            if (selected)
              Button(onPressed: onConfirm, child: Text(S.of(context).confirm)),
          ],
        ),
      ),
      selected: selected,
      // With a remote, Select on the row is the choice and its confirmation,
      // on a row that was chosen before as well.
      onPressed: usesDirectionalInput
          ? () {
              _selectSource(source);
              onConfirm?.call();
            }
          : null,
      onSelectionChange: (value) => _selectSource(value ? source : null),
    );
  }
}

class _OpenDalFormController {
  final serverController = TextEditingController();
  final folderController = TextEditingController();
  final usernameController = TextEditingController();
  final passwordController = TextEditingController();
  final bucketController = TextEditingController();
  final regionController = TextEditingController();
  final accessKeyIdController = TextEditingController();
  final secretAccessKeyController = TextEditingController();

  String get server => serverController.text;
  String get folder => folderController.text;
  String get username => usernameController.text;
  String get password => passwordController.text;
  String get bucket => bucketController.text;
  String get region => regionController.text;
  String get accessKeyId => accessKeyIdController.text;
  String get secretAccessKey => secretAccessKeyController.text;

  void dispose() {
    serverController.dispose();
    folderController.dispose();
    usernameController.dispose();
    passwordController.dispose();
    bucketController.dispose();
    regionController.dispose();
    accessKeyIdController.dispose();
    secretAccessKeyController.dispose();
  }
}
