import 'package:fluent_ui/fluent_ui.dart';

import 'settings_block.dart';

class SettingsActionBlock extends StatelessWidget {
  const SettingsActionBlock({
    super.key,
    required this.title,
    this.subtitle = '',
    required this.buttonLabel,
    required this.onPressed,
    this.filled = false,
    this.busy = false,
  });

  final String title;
  final String subtitle;
  final String buttonLabel;
  final VoidCallback? onPressed;
  final bool filled;
  final bool busy;

  @override
  Widget build(BuildContext context) {
    final effectiveOnPressed = busy ? null : onPressed;
    final Widget button = filled
        ? FilledButton(
            onPressed: effectiveOnPressed,
            child: Text(buttonLabel),
          )
        : Button(
            onPressed: effectiveOnPressed,
            child: Text(buttonLabel),
          );

    return SettingsBlock(
      title: title,
      subtitle: subtitle,
      child: busy
          ? Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                button,
                const SizedBox(width: 10),
                const SizedBox(
                  width: 16,
                  height: 16,
                  child: ProgressRing(strokeWidth: 2),
                ),
              ],
            )
          : button,
    );
  }
}
