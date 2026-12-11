import 'package:fluent_ui/fluent_ui.dart';

import 'settings_block_title.dart';

class SettingsBlock extends StatelessWidget {
  const SettingsBlock({
    super.key,
    this.icon,
    this.iconColor,
    required this.title,
    required this.subtitle,
    required this.child,
    this.radius = 4,
  });

  final IconData? icon;
  final Color? iconColor;
  final String title;
  final String subtitle;
  final Widget child;
  final double radius;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        SettingsBlockTitle(title: title, subtitle: subtitle),
        const SizedBox(height: 10),
        child,
      ],
    );
  }
}
