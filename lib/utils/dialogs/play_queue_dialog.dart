import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../widgets/playback_controller/queue.dart';
import '../../utils/l10n.dart';
import '../../providers/library_open_state.dart';
import '../../providers/playlist.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/status.dart';
import '../../widgets/router/static_content_snapshot.dart';
import 'play_on/play_on_dialog.dart';

import '../../widgets/rune_clickable.dart';
import '../router/navigation.dart';

typedef PlayOnDialogOpener = Future<void> Function(BuildContext context);

Future<void> showPlayQueueDialog(
  BuildContext context, {
  int? mixId,
  (String, String)? operator,
  PlayOnDialogOpener playOnDialog = showPlayOnDialog,
}) async {
  final remoteLibrary =
      Provider.of<LibraryOpenStateProvider>(
        context,
        listen: false,
      ).isRemoteControl;
  final parentContext = context;
  return await $showModal<void>(
    context,
    (_, $close) => _PlayQueueDialogBody(
      remoteLibrary: remoteLibrary,
      parentContext: parentContext,
      playOnDialog: playOnDialog,
      onClose: () => $close(null),
    ),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _PlayQueueDialogBody extends StatelessWidget {
  const _PlayQueueDialogBody({
    required this.remoteLibrary,
    required this.parentContext,
    required this.playOnDialog,
    required this.onClose,
  });

  final bool remoteLibrary;
  final BuildContext parentContext;
  final PlayOnDialogOpener playOnDialog;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final statusKey = context.select<
      PlaybackStatusProvider,
      ({int? index, String? item, bool ready})
    >(
      (p) => (
        index: p.playbackStatus.index,
        item: p.playbackStatus.item,
        ready: p.playbackStatus.ready,
      ),
    );
    final playlistKey = context.select<PlaylistProvider?, (int, Object?)>(
      (p) => (p?.items.length ?? 0, p?.items),
    );
    final capabilities = Provider.of<RequestCapabilitiesProvider?>(context);
    final invalidationKey = (statusKey, playlistKey, capabilities, remoteLibrary);

    return RepaintBoundary(
      child: StaticContentSnapshot(
        path: null,
        ignoreRouteAllowlist: true,
        invalidationKey: invalidationKey,
        child: ContentDialog(
          constraints: const BoxConstraints(maxWidth: 420, maxHeight: 600),
          title: Row(
            children: [
              const SizedBox(width: 12),
              Expanded(
                child: Text(
                  S.of(context).queue,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              if (!remoteLibrary)
                Tooltip(
                  message: S.of(context).playOn,
                  child: RuneClickable(
                    key: const Key('queue-play-on'),
                    child: const Icon(Symbols.cast, size: 24),
                    onPressed: () => playOnDialog(parentContext),
                  ),
                ),
              const SizedBox(width: 8),
              RuneClickable(
                onPressed: onClose,
                child: const Icon(Symbols.close, size: 24),
              ),
            ],
          ),
          content: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 240),
            child: const Align(alignment: Alignment.topCenter, child: Queue()),
          ),
        ),
      ),
    );
  }
}
