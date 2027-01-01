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
    this.trailing,
  });

  final String title;
  final String subtitle;

  final bool value;
  final Function(bool)? onChanged;
  final bool busy;
  final Widget? trailing;

  Widget buildDefaultContent(BuildContext context) {
    final s = S.of(context);
    final toggle = ToggleSwitch(
      checked: value,
      onChanged: busy ? null : onChanged,
      content: Text(value ? s.toggleOn : s.toggleOff),
    );
    if (!busy && trailing == null) return toggle;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        toggle,
        if (busy) ...[
          const SizedBox(width: 10),
          const SizedBox(
            width: 16,
            height: 16,
            child: ProgressRing(strokeWidth: 2),
          ),
        ],
        if (trailing != null) ...[
          const SizedBox(width: 8),
          trailing!,
        ],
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
