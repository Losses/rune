import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import 'settings_box_base.dart';

class SettingsBoxToggle extends StatelessWidget {
  const SettingsBoxToggle({
    super.key,
    required this.title,
    required this.subtitle,
    required this.value,
    required this.onChanged,
    this.busy = false,
  });

  final String title;
  final String subtitle;

  final bool value;
  final Function(bool)? onChanged;
  final bool busy;

  Widget buildDefaultContent(BuildContext context) {
    final s = S.of(context);
    final toggle = ToggleSwitch(
      checked: value,
      onChanged: busy ? null : onChanged,
      content: Text(value ? s.toggleOn : s.toggleOff),
    );
    if (!busy) return toggle;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        toggle,
        const SizedBox(width: 10),
        const SizedBox(
          width: 16,
          height: 16,
          child: ProgressRing(strokeWidth: 2),
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    return SettingsBoxBase(
      title: title,
      subtitle: subtitle,
      buildDefaultContent: buildDefaultContent,
    );
  }
}
