import 'package:fluent_ui/fluent_ui.dart';

import 'settings_box_base.dart';

class SettingsBoxComboBoxItem<T> {
  final T value;
  final String title;

  const SettingsBoxComboBoxItem({
    required this.value,
    required this.title,
  });
}

class SettingsBoxComboBox<T> extends StatelessWidget {
  const SettingsBoxComboBox({
    super.key,
    required this.title,
    required this.subtitle,
    required this.value,
    required this.items,
    required this.onChanged,
    this.icon,
    this.iconColor,
  });

  final String title;
  final String subtitle;
  final IconData? icon;
  final Color? iconColor;

  final T value;
  final List<SettingsBoxComboBoxItem<T>> items;
  final Function(T?)? onChanged;

  Widget buildDefaultContent(BuildContext context) {
    return ComboBox<T>(
      isExpanded: true,
      value: value,
      items: items
          .map(
            (x) => ComboBoxItem<T>(
              value: x.value,
              child: Text(x.title),
            ),
          )
          .toList(),
      onChanged: onChanged,
    );
  }

  @override
  Widget build(BuildContext context) {
    return SettingsBoxBase(
      icon: icon,
      iconColor: iconColor,
      title: title,
      subtitle: subtitle,
      buildDefaultContent: buildDefaultContent,
    );
  }
}
