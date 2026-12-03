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

  Widget buildExpanderContent(BuildContext context) {
    final onChanged = busy ? null : this.onChanged;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (busy)
          const Padding(
            padding: EdgeInsets.symmetric(vertical: 4),
            child: SizedBox(
              width: 16,
              height: 16,
              child: ProgressRing(strokeWidth: 2),
            ),
          ),
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 4),
          child: RadioButton(
            checked: value,
            content: Text(S.of(context).enable),
            onChanged: onChanged == null
                ? null
                : (isChecked) {
                    if (isChecked) onChanged(true);
                  },
          ),
        ),
        Padding(
          padding: const EdgeInsets.symmetric(vertical: 4),
          child: RadioButton(
            checked: !value,
            content: Text(S.of(context).disable),
            onChanged: onChanged == null
                ? null
                : (isChecked) {
                    if (isChecked) onChanged(false);
                  },
          ),
        ),
      ],
    );
  }

  Widget buildDefaultContent(BuildContext context) {
    final toggle = ToggleSwitch(
      checked: value,
      onChanged: busy ? null : onChanged,
    );
    if (!busy) return toggle;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        const SizedBox(
          width: 16,
          height: 16,
          child: ProgressRing(strokeWidth: 2),
        ),
        const SizedBox(width: 10),
        toggle,
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    return SettingsBoxBase(
      title: title,
      subtitle: subtitle,
      buildExpanderContent: buildExpanderContent,
      buildDefaultContent: buildDefaultContent,
    );
  }
}
