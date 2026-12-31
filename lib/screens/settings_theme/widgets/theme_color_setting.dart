import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../utils/ax_shadow.dart';
import '../../../utils/color_brightness.dart';
import '../../../utils/color_contrast.dart';
import '../../../utils/dialogs/settings/show_theme_color_picker_dialog.dart';
import '../../../utils/theme_color_manager.dart';
import '../../../widgets/tile/tile.dart';
import '../../../widgets/settings/settings_block.dart';
import '../../../constants/configurations.dart';
import '../../../constants/settings_manager.dart';

import '../constants/colors.dart';

const List<String> _defaultQuickPickColorKeys = [
  'KARAKURENAI',
  'YAMABUKI',
  'MIDORI',
  'GUNJYO',
  'KIKYO',
];

class ThemeColorSetting extends StatefulWidget {
  const ThemeColorSetting({super.key});

  @override
  ThemeColorSettingState createState() => ThemeColorSettingState();
}

class ThemeColorSettingState extends State<ThemeColorSetting> {
  Color? themeColor;

  @override
  void initState() {
    super.initState();
    _loadThemeColor();
  }

  Future<void> _loadThemeColor() async {
    final storedTheme = await $settingsManager.getValue<int>(kThemeColorKey);
    if (!mounted) return;
    setState(() {
      themeColor = storedTheme != null ? Color(storedTheme) : null;
    });
  }

  Future<void> _updateThemeColor(Color? newThemeColor) async {
    setState(() {
      themeColor = newThemeColor;
      ThemeColorManager().updateUserSelectedColor(newThemeColor);
    });

    if (newThemeColor == null) {
      await $settingsManager.removeValue(kThemeColorKey);
    } else {
      await $settingsManager.setValue(kThemeColorKey, newThemeColor.hexValue);
    }
  }

  List<MapEntry<String, Color>> _quickPickSwatches() {
    final defaults = <MapEntry<String, Color>>[
      for (final key in _defaultQuickPickColorKeys)
        if (colors[key] case final color?) MapEntry(key, color),
    ];

    final selected = themeColor;
    if (selected == null || defaults.any((entry) => entry.value == selected)) {
      return defaults;
    }

    MapEntry<String, Color>? selectedEntry;
    for (final entry in colors.entries) {
      if (entry.value == selected) {
        selectedEntry = entry;
        break;
      }
    }
    selectedEntry ??= MapEntry(
      '#${selected.hexValue.toRadixString(16).padLeft(8, '0').substring(2).toUpperCase()}',
      selected,
    );

    return [selectedEntry, ...defaults.take(4)];
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final quickPickSwatches = _quickPickSwatches();

    return SettingsBlock(
      title: s.themeColor,
      subtitle: s.themeColorSubtitle,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          Checkbox(
            content: Text(s.followSystemTheme),
            checked: themeColor == null,
            onChanged: (isChecked) {
              _updateThemeColor(null);
            },
          ),
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final entry in quickPickSwatches)
                SizedBox(
                  width: 40,
                  height: 40,
                  child: Tooltip(
                    message: entry.key,
                    child: Tile(
                      onPressed: () {
                        _updateThemeColor(entry.value);
                      },
                      child: Container(
                        color: entry.value,
                        child: entry.value == themeColor
                            ? Icon(
                                Symbols.check,
                                color: contrastColorFor(entry.value),
                                shadows: axShadow(4),
                              )
                            : null,
                      ),
                    ),
                  ),
                ),
              SizedBox(
                width: 40,
                height: 40,
                child: Tooltip(
                  message: s.themeColor,
                  child: Tile(
                    onPressed: () => showThemeColorPickerDialog(
                      context,
                      selectedColor: themeColor,
                      onSelectColor: _updateThemeColor,
                    ),
                    child: ColoredBox(
                      color: theme.resources.controlFillColorDefault,
                      child: Center(
                        child: Icon(
                          Symbols.add,
                          size: 20,
                          color: theme.resources.textFillColorPrimary,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
