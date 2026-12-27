import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../../bindings/bindings.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';
import '../../../utils/api/set_apple_music_visuals.dart';
import '../../../utils/dialogs/information/error.dart';
import '../../../utils/l10n.dart';
import '../../../widgets/settings/settings_action_block.dart';
import '../../../widgets/settings/settings_box_toggle.dart';

/// Where the user allows an app to record the sound of other apps.
final _systemAudioPermissionPage = Uri.parse(
  'x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture',
);

/// Lets the visuals follow the tracks that Apple Music plays, and says what
/// stands in the way. Left out where it has no use: on a system that cannot do
/// it, or without an Apple Music that can play.
class AppleMusicVisualsSetting extends StatefulWidget {
  const AppleMusicVisualsSetting({
    super.key,
    this.apply = setAppleMusicVisuals,
  });

  /// Tells Rust what the user chose.
  final void Function(bool enabled) apply;

  @override
  State<AppleMusicVisualsSetting> createState() =>
      _AppleMusicVisualsSettingState();
}

class _AppleMusicVisualsSettingState extends State<AppleMusicVisualsSetting> {
  bool _enabled = false;

  /// Counts what the user chose, also on earlier visits to the page, as only
  /// the latest choice matters.
  static int _choices = 0;
  AppleMusicVisualsChanged? _report =
      AppleMusicVisualsChanged.latestRustSignal?.message;
  late final StreamSubscription<void> _reports;

  @override
  void initState() {
    super.initState();
    _reports = AppleMusicVisualsChanged.rustSignalStream.listen(
      (event) => setState(() => _report = event.message),
    );
    _load();
  }

  @override
  void dispose() {
    _reports.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    final choices = _choices;
    final stored = await $settingsManager.getValue<bool>(kAppleMusicVisualsKey);
    if (!mounted || choices != _choices) return;
    setState(() => _enabled = stored ?? false);
  }

  Future<void> _update(bool enabled) async {
    final choice = ++_choices;
    // The user may leave this page before the disk answers.
    final navigator = Navigator.of(context, rootNavigator: true);
    setState(() => _enabled = enabled);
    // Turned off means that nothing listens, also when the disk is full. Each
    // choice reaches Rust, as turning it off and on is how the user tries again.
    widget.apply(enabled);
    try {
      await $settingsManager.setValue(kAppleMusicVisualsKey, enabled);
    } on Object catch (error) {
      if (choice != _choices || !navigator.mounted) return;
      final s = S.of(navigator.context);
      await showErrorDialog(
        context: navigator.context,
        title: s.appleMusicVisuals,
        errorMessage: s.appleMusicVisualsNotSaved,
        technicalDetails: '$error',
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final report = _report;
    if (report == null || !(report.available || _enabled)) {
      return const SizedBox.shrink();
    }

    final s = S.of(context);
    final state = _enabled ? report.state : AppleMusicVisualsState.off;
    final toggle = SettingsBoxToggle(
      title: s.appleMusicVisuals,
      subtitle: switch (state) {
        AppleMusicVisualsState.playsElsewhere =>
          s.appleMusicVisualsPlaysElsewhere,
        AppleMusicVisualsState.anotherAppPlays =>
          s.appleMusicVisualsAnotherAppPlays,
        AppleMusicVisualsState.failed => s.appleMusicVisualsFailed,
        _ => s.appleMusicVisualsSubtitle,
      },
      value: _enabled,
      onChanged: _update,
    );
    if (state != AppleMusicVisualsState.noSound) return toggle;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        toggle,
        const SizedBox(height: 28),
        SettingsActionBlock(
          title: s.appleMusicVisualsNoSound,
          subtitle: s.appleMusicVisualsNoSoundSubtitle,
          buttonLabel: s.openSystemSettings,
          onPressed: () => launchUrl(_systemAudioPermissionPage),
        ),
      ],
    );
  }
}
