import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/api/online_lyrics.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_box_toggle.dart';

/// Device-wide toggle for looking up lyrics from LRCLIB when no local or
/// service-provided lyrics are found.
class OnlineLyricsSetting extends StatefulWidget {
  const OnlineLyricsSetting({
    super.key,
    this.loadOnlineLyrics = getOnlineLyrics,
    this.saveOnlineLyrics = setOnlineLyrics,
    this.updates,
  });

  final Future<bool> Function() loadOnlineLyrics;
  final Future<void> Function(bool enabled) saveOnlineLyrics;
  final Stream<bool>? updates;

  @override
  State<OnlineLyricsSetting> createState() => _OnlineLyricsSettingState();
}

class _OnlineLyricsSettingState extends State<OnlineLyricsSetting> {
  bool _enabled = false;
  bool _loaded = false;
  bool _saving = false;
  int _version = 0;
  StreamSubscription<bool>? _subscription;

  @override
  void initState() {
    super.initState();
    _subscribeUpdates();
    _load();
  }

  @override
  void didUpdateWidget(covariant OnlineLyricsSetting oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.updates != oldWidget.updates) {
      _subscription?.cancel();
      _subscribeUpdates();
    }
  }

  void _subscribeUpdates() {
    final stream =
        widget.updates ??
        OnlineLyricsSettingsUpdated.rustSignalStream.map(
          (event) => event.message.enabled,
        );
    _subscription = stream.listen((enabled) {
      if (!mounted) return;
      _version++;
      setState(() {
        _enabled = enabled;
        _loaded = true;
      });
    });
  }

  @override
  void dispose() {
    _subscription?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    final version = _version;
    try {
      final enabled = await widget.loadOnlineLyrics();
      if (!mounted || _version != version) return;
      setState(() {
        _enabled = enabled;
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

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return SettingsBoxToggle(
      title: s.onlineLyrics,
      subtitle: s.onlineLyricsSubtitle,
      value: _enabled,
      onChanged: (!_loaded || _saving) ? null : _update,
    );
  }
}
