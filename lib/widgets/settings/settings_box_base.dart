import 'package:fluent_ui/fluent_ui.dart';

import 'settings_block.dart';

class SettingsBoxBase extends StatelessWidget {
  const SettingsBoxBase({
    super.key,
    required this.title,
    required this.subtitle,
    this.buildExpanderContent,
    required this.buildDefaultContent,
    this.icon,
    this.iconColor,
  });

  final String title;
  final String subtitle;
  final IconData? icon;
  final Color? iconColor;
  final Widget Function(BuildContext)? buildExpanderContent;
  final Widget Function(BuildContext) buildDefaultContent;

  @override
  Widget build(BuildContext context) {
    return SettingsBlock(
      icon: icon,
      iconColor: iconColor,
      title: title,
      subtitle: subtitle,
      child: buildDefaultContent(context),
    );
  }
}
