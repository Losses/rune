import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/api/online_lyrics.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/dialogs/settings/show_online_lyrics_cache_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_box_toggle.dart';

/// Device-wide toggle and cache control for looking up lyrics from LRCLIB when
/// no local or service-provided lyrics are found.
class OnlineLyricsSetting extends StatefulWidget {
  const OnlineLyricsSetting({
    super.key,
    this.loadOnlineLyricsStatus,
    this.loadOnlineLyrics = getOnlineLyrics,
    this.saveOnlineLyrics = setOnlineLyrics,
    this.clearCache = clearOnlineLyricsCache,
    this.statusUpdates,
    this.updates,
  });

  final Future<OnlineLyricsStatus> Function()? loadOnlineLyricsStatus;
  final Future<bool> Function() loadOnlineLyrics;
  final Future<void> Function(bool enabled) saveOnlineLyrics;
  final Future<OnlineLyricsStatus> Function() clearCache;
  final Stream<OnlineLyricsStatus>? statusUpdates;
  final Stream<bool>? updates;

  @override
  State<OnlineLyricsSetting> createState() => _OnlineLyricsSettingState();
}

class _OnlineLyricsSettingState extends State<OnlineLyricsSetting> {
  bool _enabled = false;
  int _cachedTracks = 0;
  int _cacheEntries = 0;
  int _cacheSizeBytes = 0;
  int _cacheGeneration = 0;
  bool _loaded = false;
  bool _saving = false;
  int _version = 0;
  StreamSubscription<OnlineLyricsStatus>? _statusSubscription;
  StreamSubscription<bool>? _boolSubscription;

  OnlineLyricsStatus get _currentStatus => OnlineLyricsStatus(
    enabled: _enabled,
    cachedTracks: _cachedTracks,
    cacheEntries: _cacheEntries,
    cacheSizeBytes: _cacheSizeBytes,
    cacheGeneration: _cacheGeneration,
  );

  @override
  void initState() {
    super.initState();
    _subscribeUpdates();
    _load();
  }

  @override
  void didUpdateWidget(covariant OnlineLyricsSetting oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.statusUpdates != oldWidget.statusUpdates ||
        widget.updates != oldWidget.updates) {
      _cancelSubscriptions();
      _subscribeUpdates();
    }
  }

  void _cancelSubscriptions() {
    _statusSubscription?.cancel();
    _statusSubscription = null;
    _boolSubscription?.cancel();
    _boolSubscription = null;
  }

  void _subscribeUpdates() {
    if (widget.statusUpdates != null) {
      _statusSubscription = widget.statusUpdates!.listen(_applyStatus);
    } else if (widget.updates != null) {
      _boolSubscription = widget.updates!.listen((enabled) {
        if (!mounted) return;
        _version++;
        setState(() {
          _enabled = enabled;
          _loaded = true;
        });
      });
    } else {
      _statusSubscription = OnlineLyricsSettingsUpdated.rustSignalStream
          .map(
            (event) => OnlineLyricsStatus(
              enabled: event.message.enabled,
              cachedTracks: event.message.cachedTracks.toInt(),
              cacheEntries: event.message.cacheEntries.toInt(),
              cacheSizeBytes: event.message.cacheSizeBytes.toInt(),
              cacheGeneration: event.message.cacheGeneration.toInt(),
            ),
          )
          .listen(_applyStatus);
    }
  }

  void _applyStatus(OnlineLyricsStatus status) {
    if (!mounted) return;
    _version++;
    setState(() {
      _enabled = status.enabled;
      _cachedTracks = status.cachedTracks;
      _cacheEntries = status.cacheEntries;
      _cacheSizeBytes = status.cacheSizeBytes;
      _cacheGeneration = status.cacheGeneration;
      _loaded = true;
    });
  }

  Future<OnlineLyricsStatus> _loadStatus() async {
    if (widget.loadOnlineLyricsStatus != null) {
      return widget.loadOnlineLyricsStatus!();
    }
    if (widget.loadOnlineLyrics != getOnlineLyrics) {
      final enabled = await widget.loadOnlineLyrics();
      return OnlineLyricsStatus(enabled: enabled);
    }
    return getOnlineLyricsStatus();
  }

  @override
  void dispose() {
    _cancelSubscriptions();
    super.dispose();
  }

  Future<void> _load() async {
    final version = _version;
    try {
      final status = await _loadStatus();
      if (!mounted || _version != version) return;
      setState(() {
        _enabled = status.enabled;
        _cachedTracks = status.cachedTracks;
        _cacheEntries = status.cacheEntries;
        _cacheSizeBytes = status.cacheSizeBytes;
        _cacheGeneration = status.cacheGeneration;
        _loaded = true;
      });
    } catch (error) {
      if (!mounted || _version != version) return;
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.onlineLyrics,
        errorMessage: requestErrorText(s, error),
      );
    }
  }

  Future<void> _update(bool enabled) async {
    final before = _enabled;
    final version = ++_version;
    setState(() {
      _enabled = enabled;
      _saving = true;
    });
    Object? error;
    try {
      await widget.saveOnlineLyrics(enabled);
    } catch (exception) {
      error = exception;
    }
    if (!mounted) return;
    setState(() {
      _saving = false;
      if (error != null && _version == version) _enabled = before;
    });
    if (error != null) {
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.onlineLyrics,
        errorMessage: requestErrorText(s, error),
      );
    }
  }

  Future<void> _openCacheSheet() async {
    final Stream<OnlineLyricsStatus>? dialogUpdates;
    if (widget.statusUpdates != null) {
      dialogUpdates = widget.statusUpdates;
    } else if (widget.updates != null) {
      dialogUpdates = widget.updates!.map(
        (enabled) => OnlineLyricsStatus(
          enabled: enabled,
          cachedTracks: _cachedTracks,
          cacheEntries: _cacheEntries,
          cacheSizeBytes: _cacheSizeBytes,
          cacheGeneration: _cacheGeneration,
        ),
      );
    } else {
      dialogUpdates = null;
    }
    await showOnlineLyricsCacheDialog(
      context,
      loadStatus: _loadStatus,
      clearCache: widget.clearCache,
      statusUpdates: dialogUpdates,
      initialStatus: _loaded ? _currentStatus : null,
      onStatusChanged: _applyStatus,
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    return SettingsBoxToggle(
      title: s.onlineLyrics,
      subtitle: s.onlineLyricsSubtitle,
      value: _enabled,
      busy: _saving,
      onChanged: (!_loaded || _saving) ? null : _update,
      trailing: Tooltip(
        message: s.onlineLyricsCache,
        child: IconButton(
          iconButtonMode: IconButtonMode.small,
          icon: Icon(
            Symbols.info,
            size: 16,
            color: theme.resources.textFillColorSecondary,
          ),
          onPressed: _saving ? null : _openCacheSheet,
        ),
      ),
    );
  }
}
