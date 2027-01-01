import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../l10n/app_localizations.dart';
import '../../../utils/api/online_lyrics.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/responsive_dialog_actions.dart';

/// Opens a modal sheet showing live online lyrics cache usage and allowing
/// in-place cache clearing without leaving the settings page.
Future<void> showOnlineLyricsCacheDialog(
  BuildContext context, {
  Future<OnlineLyricsStatus> Function() loadStatus = getOnlineLyricsStatus,
  Future<OnlineLyricsStatus> Function() clearCache = clearOnlineLyricsCache,
  Stream<OnlineLyricsStatus>? statusUpdates,
  OnlineLyricsStatus? initialStatus,
  void Function(OnlineLyricsStatus status)? onStatusChanged,
}) async {
  await $showModal<void>(
    context,
    (context, close) => _OnlineLyricsCacheDialog(
      onClose: () => close(null),
      loadStatus: loadStatus,
      clearCache: clearCache,
      statusUpdates: statusUpdates,
      initialStatus: initialStatus,
      onStatusChanged: onStatusChanged,
    ),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _OnlineLyricsCacheDialog extends StatefulWidget {
  const _OnlineLyricsCacheDialog({
    required this.onClose,
    required this.loadStatus,
    required this.clearCache,
    this.statusUpdates,
    this.initialStatus,
    this.onStatusChanged,
  });

  final VoidCallback onClose;
  final Future<OnlineLyricsStatus> Function() loadStatus;
  final Future<OnlineLyricsStatus> Function() clearCache;
  final Stream<OnlineLyricsStatus>? statusUpdates;
  final OnlineLyricsStatus? initialStatus;
  final void Function(OnlineLyricsStatus status)? onStatusChanged;

  @override
  State<_OnlineLyricsCacheDialog> createState() =>
      _OnlineLyricsCacheDialogState();
}

class _OnlineLyricsCacheDialogState extends State<_OnlineLyricsCacheDialog> {
  OnlineLyricsStatus? _status;
  Object? _loadError;
  bool _loading = false;
  bool _clearing = false;
  int _version = 0;
  StreamSubscription<OnlineLyricsStatus>? _subscription;

  bool get _loaded => _status != null;
  bool get _hasCachedData => _status?.hasCachedData ?? false;

  @override
  void initState() {
    super.initState();
    _status = widget.initialStatus;
    _subscribeUpdates();
    _refresh();
  }

  void _subscribeUpdates() {
    final stream =
        widget.statusUpdates ??
        OnlineLyricsSettingsUpdated.rustSignalStream.map(
          (event) => OnlineLyricsStatus(
            enabled: event.message.enabled,
            cachedTracks: event.message.cachedTracks.toInt(),
            cacheEntries: event.message.cacheEntries.toInt(),
            cacheSizeBytes: event.message.cacheSizeBytes.toInt(),
            cacheGeneration: event.message.cacheGeneration.toInt(),
          ),
        );
    _subscription = stream.listen((status) {
      if (!mounted) return;
      _version++;
      setState(() {
        _status = status;
        _loading = false;
        _loadError = null;
      });
      widget.onStatusChanged?.call(status);
    });
  }

  @override
  void dispose() {
    _subscription?.cancel();
    super.dispose();
  }

  Future<void> _refresh() async {
    final version = _version;
    if (mounted) {
      setState(() {
        _loading = true;
        _loadError = null;
      });
    }
    try {
      final status = await widget.loadStatus();
      if (!mounted || _version != version) return;
      setState(() {
        _status = status;
        _loading = false;
        _loadError = null;
      });
      widget.onStatusChanged?.call(status);
    } catch (error) {
      if (!mounted || _version != version) return;
      setState(() {
        _loading = false;
        _loadError = error;
      });
    }
  }

  Future<void> _clear() async {
    final version = ++_version;
    setState(() {
      _clearing = true;
    });
    Object? error;
    OnlineLyricsStatus? cleared;
    try {
      cleared = await widget.clearCache();
    } catch (exception) {
      error = exception;
    }
    if (!mounted) return;
    setState(() {
      _clearing = false;
      if (cleared != null && _version == version) {
        _status = cleared;
        _loadError = null;
      }
    });
    if (cleared != null && _version == version) {
      widget.onStatusChanged?.call(cleared);
    }
    if (error != null) {
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.onlineLyricsCache,
        errorMessage: requestErrorText(s, error),
      );
    }
  }

  String _cacheStatusText(AppLocalizations s, BuildContext context) {
    final status = _status!;
    if (!status.hasCachedData) {
      return s.onlineLyricsCacheEmpty;
    }
    final locale = Localizations.localeOf(context).toLanguageTag();
    final size = formatOnlineLyricsCacheSize(
      status.cacheSizeBytes,
      locale: locale,
    );
    if (status.cachedTracks > 0) {
      return s.onlineLyricsCacheSummary(status.cachedTracks, size);
    }
    return s.onlineLyricsCacheEntriesSummary(status.cacheEntries, size);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final secondaryColor = theme.resources.textFillColorSecondary;
    final showRetry = !_loaded && _loadError != null;

    Widget statusRow;
    if (!_loaded && _loading) {
      statusRow = const SizedBox(
        width: 16,
        height: 16,
        child: ProgressRing(strokeWidth: 2),
      );
    } else if (showRetry) {
      statusRow = Text(
        requestErrorText(s, _loadError!),
        style: theme.typography.body?.copyWith(color: secondaryColor),
      );
    } else {
      statusRow = Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Flexible(
            child: Text(
              _cacheStatusText(s, context),
              style: theme.typography.body,
            ),
          ),
          if (_clearing) ...[
            const SizedBox(width: 8),
            const SizedBox(
              width: 14,
              height: 14,
              child: ProgressRing(strokeWidth: 2),
            ),
          ],
        ],
      );
    }

    final primaryButton = showRetry
        ? FilledButton(
            onPressed: _loading ? null : _refresh,
            child: Text(s.retry),
          )
        : FilledButton(
            onPressed: (!_loaded || _clearing || !_hasCachedData)
                ? null
                : _clear,
            child: Text(s.clearOnlineLyricsCache),
          );

    final closeButton = Button(
      onPressed: _clearing ? null : widget.onClose,
      child: Text(s.close),
    );

    return ContentDialog(
      title: Text(s.onlineLyricsCache),
      content: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            statusRow,
            const SizedBox(height: 12),
            Text(
              s.clearOnlineLyricsCacheSubtitle,
              style: theme.typography.caption?.copyWith(
                color: secondaryColor,
                height: 1.4,
              ),
            ),
          ],
        ),
      ),
      actions: [ResponsiveDialogActions(primaryButton, closeButton)],
    );
  }
}
