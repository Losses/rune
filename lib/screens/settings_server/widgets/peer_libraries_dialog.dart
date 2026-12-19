import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/library_manager.dart';
import '../../../providers/library_registry.dart';
import '../../../utils/api/library_registry.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/failed_to_initialize_library.dart';
import '../../../utils/dialogs/subsonic/subsonic_relogin_dialog.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/l10n.dart';
import '../../../utils/library_ui/library_ui_state.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/no_shortcuts.dart';
import '../../../widgets/settings/settings_tile_title.dart';

typedef PeerLibrariesLoader =
    Future<ListPeerLibrariesResponse> Function(String fingerprint);
typedef PeerLibraryAdder =
    Future<AddRemoteLibraryResponse> Function(
      PeerLibrary library,
      String fingerprint,
    );
typedef PeerInitialSyncTracker =
    Future<void> Function(
      String recordId,
      String libraryId,
      String ownerFingerprint,
    );

class PeerLibraryRow extends StatelessWidget {
  const PeerLibraryRow({
    super.key,
    required this.library,
    required this.selected,
    required this.subtitle,
    required this.actionsBuilder,
    required this.onSelectionChange,
    this.showActions,
    this.focusNode,
    this.onPressed,
  });

  final PeerLibrary library;
  final bool selected;

  /// Whether the actions are shown. Those of the selected row by default.
  final bool? showActions;

  /// The node of the row, for an owner that moves the focus to it. The row
  /// makes its own when null.
  final FocusNode? focusNode;

  /// Takes a press of the row in place of [onSelectionChange], which a row
  /// that is selected already does not call.
  final VoidCallback? onPressed;
  final String subtitle;
  final Widget Function(BuildContext) actionsBuilder;
  final ValueChanged<bool> onSelectionChange;

  @override
  Widget build(BuildContext context) => ListTile.selectable(
    focusNode: focusNode,
    onPressed: onPressed,
    title: SettingsTileTitle(
      icon: Symbols.library_music,
      title: library.alias,
      subtitle: subtitle,
      showActions: showActions ?? selected,
      actionsBuilder: actionsBuilder,
    ),
    selected: selected,
    onSelectionChange: onSelectionChange,
  );
}

class PeerLibrariesDialog extends StatefulWidget {
  final ClientSummary client;
  final void Function() close;
  final PeerLibrariesLoader loadLibraries;
  final PeerLibraryAdder addLibrary;
  final PeerInitialSyncTracker? trackPeerInitialSync;

  /// Shows the library just opened; the library page by default.
  final void Function() showLibrary;

  const PeerLibrariesDialog({
    super.key,
    required this.client,
    required this.close,
    this.loadLibraries = listPeerLibraries,
    this.addLibrary = addRemoteLibrary,
    this.trackPeerInitialSync,
    this.showLibrary = _showLibraryPage,
  });

  static void _showLibraryPage() => $push('/library');

  @override
  State<PeerLibrariesDialog> createState() => _PeerLibrariesDialogState();
}

class _PeerLibrariesDialogState extends State<PeerLibrariesDialog> {
  ListPeerLibrariesResponse? response;
  RequestFailure? failure;
  bool failed = false;
  String? selectedLibraryId;
  /// The local record of each added library, by its kind and id: a replica
  /// and a streaming service record of one peer may share a library id.
  final paths = <(PeerLibraryKind, String), String>{};
  final busy = <String>{};

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final registry = Provider.of<LibraryRegistryProvider>(
      context,
      listen: false,
    );
    try {
      final result = await widget.loadLibraries(widget.client.fingerprint);
      if (mounted) setState(() => response = result);
      if (result.libraries.any((e) => e.added)) {
        await registry.refresh();
        if (mounted) {
          setState(() {
            for (final record in registry.records) {
              if (record.kind case LibraryRecordKindSummaryReplica(
                :final libraryId,
                :final ownerFingerprint,
              )) {
                if (ownerFingerprint == widget.client.fingerprint) {
                  paths[(PeerLibraryKind.native, libraryId)] = record.recordId;
                }
              } else if (record.kind
                  case LibraryRecordKindSummaryRunePeerService(
                    :final libraryId,
                    :final ownerFingerprint,
                  )) {
                if (ownerFingerprint == widget.client.fingerprint) {
                  paths[(PeerLibraryKind.remoteService, libraryId)] =
                      record.recordId;
                }
              }
            }
          });
        }
      }
    } on RequestFailure catch (error) {
      if (mounted) setState(() => failure = error);
    } catch (error) {
      if (mounted) {
        setState(() => failed = true);
        await _showError(error);
      }
    }
  }

  Future<void> _showError(Object error) => showErrorDialog(
    context: context,
    title: S.of(context).deviceLibraries,
    errorMessage: requestErrorText(S.of(context), error),
  );

  Future<void> _add(PeerLibrary library) async {
    setState(() => busy.add(library.libraryId));
    try {
      final added = await widget.addLibrary(library, widget.client.fingerprint);
      if (!mounted) return;
      final registry = Provider.of<LibraryRegistryProvider>(
        context,
        listen: false,
      );
      await registry.refresh();
      LibraryRecordSummary? record;
      for (final candidate in registry.records) {
        if (candidate.recordId == added.recordId) {
          record = candidate;
          break;
        }
      }
      if (!mounted || record == null) return;
      // Resolved before the dialog closes: a fresh replica's initial metadata
      // sync is shown full-screen, as a new local library's first scan is.
      final libraryManager = widget.trackPeerInitialSync == null
          ? Provider.of<LibraryManagerProvider>(context, listen: false)
          : null;
      try {
        await openLibraryWithSubsonicRelogin(
          context,
          registry,
          record.recordId,
        );
      } catch (error) {
        if (!mounted) return;
        final s = S.of(context);
        await showFailedToInitializeLibrary(
          context,
          libraryFailureMessage(s, error),
          technicalDetails: libraryFailureDetails(s, error),
        );
        $$replace('/');
        return;
      }
      if (!mounted) return;
      widget.close();
      // Only a replica copies the library's metadata here: a peer's streaming
      // service is browsed in place and has no initial sync to wait for.
      if (record.kind is! LibraryRecordKindSummaryReplica) {
        widget.showLibrary();
        return;
      }
      await (widget.trackPeerInitialSync ??
          (recordId, libraryId, ownerFingerprint) =>
              libraryManager!.trackPeerInitialSync(
                recordId,
                libraryId: libraryId,
                ownerFingerprint: ownerFingerprint,
              ))(record.recordId, library.libraryId, widget.client.fingerprint);
    } on RequestFailure catch (error) {
      if (mounted) await _showError(error);
    } catch (error) {
      if (mounted) await _showError(error);
    } finally {
      if (mounted) setState(() => busy.remove(library.libraryId));
    }
  }

  Future<void> _open(String path) async {
    final registry = Provider.of<LibraryRegistryProvider>(
      context,
      listen: false,
    );
    try {
      await openLibraryWithSubsonicRelogin(context, registry, path);
    } catch (error) {
      if (!mounted) return;
      final s = S.of(context);
      await showFailedToInitializeLibrary(
        context,
        libraryFailureMessage(s, error),
        technicalDetails: libraryFailureDetails(s, error),
      );
      if (mounted) $$replace('/');
      return;
    }
    widget.close();
    widget.showLibrary();
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final state = peerLibrariesState(s, response, failure: failure);
    return NoShortcuts(
      ContentDialog(
        title: Column(children: [SizedBox(height: 8), Text(s.deviceLibraries)]),
        content: failed
            ? Text(s.unknownError)
            : switch (state.status) {
                PeerLibrariesStatus.loading => const Center(
                  child: ProgressRing(),
                ),
                PeerLibrariesStatus.error => Text(state.error!),
                PeerLibrariesStatus.empty => Text(s.noSharedLibraries),
                PeerLibrariesStatus.rows => SizedBox(
                  width: 420,
                  height: 420,
                  child: ListView.builder(
                    itemCount: state.libraries.length,
                    itemBuilder: (context, index) {
                      final library = state.libraries[index];
                      final selected = selectedLibraryId == library.libraryId;
                      final path = paths[(library.kind, library.libraryId)];
                      final isRemoteService =
                          library.kind == PeerLibraryKind.remoteService;
                      final canAdd =
                          isRemoteService ||
                          library.sync != DeviceSyncLevel.none;
                      final subtitle = !canAdd
                          ? s.libraryNotShared
                          : isRemoteService
                          ? (library.added ? s.sharedLibraryAdded : '')
                          : library.sync == DeviceSyncLevel.pull
                          ? s.readOnly
                          : library.added
                          ? s.sharedLibraryAdded
                          : '';
                      return PeerLibraryRow(
                        library: library,
                        selected: selected,
                        subtitle: subtitle,
                        onSelectionChange: (_) => setState(
                          () => selectedLibraryId = library.libraryId,
                        ),
                        actionsBuilder: (context) => Row(
                          children: [
                            if (library.added && path != null)
                              Button(
                                onPressed: () => _open(path),
                                child: Text(s.openSharedLibrary),
                              )
                            else
                              Button(
                                onPressed:
                                    busy.contains(library.libraryId) || !canAdd
                                    ? null
                                    : () => _add(library),
                                child: Text(s.addSharedLibrary),
                              ),
                          ],
                        ),
                      );
                    },
                  ),
                ),
              },
        actions: [Button(onPressed: widget.close, child: Text(s.close))],
      ),
    );
  }
}
