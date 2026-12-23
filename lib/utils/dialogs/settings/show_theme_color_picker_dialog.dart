import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../screens/settings_theme/constants/colors.dart';
import '../../../utils/ax_shadow.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/tile/tile.dart';

Future<void> showThemeColorPickerDialog(
  BuildContext context, {
  required Color? selectedColor,
  required ValueChanged<Color> onSelectColor,
}) async {
  await $showModal<void>(
    context,
    (context, close) => _ThemeColorPickerDialog(
      initialColor: selectedColor,
      onSelectColor: onSelectColor,
      onClose: () => close(null),
    ),
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _ThemeColorPickerDialog extends StatefulWidget {
  const _ThemeColorPickerDialog({
    required this.initialColor,
    required this.onSelectColor,
    required this.onClose,
  });

  final Color? initialColor;
  final ValueChanged<Color> onSelectColor;
  final VoidCallback onClose;

  @override
  State<_ThemeColorPickerDialog> createState() =>
      _ThemeColorPickerDialogState();
}

class _ThemeColorPickerDialogState extends State<_ThemeColorPickerDialog> {
  late Color? _selectedColor = widget.initialColor;

  void _selectColor(Color color) {
    setState(() {
      _selectedColor = color;
    });
    widget.onSelectColor(color);
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);

    return ContentDialog(
      title: Text(s.themeColor),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 420),
        child: SingleChildScrollView(
          child: Wrap(
            spacing: 8,
            runSpacing: 8,
            children: colors.entries.map((entry) {
              return SizedBox(
                width: 40,
                height: 40,
                child: Tooltip(
                  message: entry.key,
                  child: Tile(
                    onPressed: () => _selectColor(entry.value),
                    child: Container(
                      color: entry.value,
                      child: entry.value == _selectedColor
                          ? Icon(
                              Symbols.check,
                              color: Colors.white,
                              shadows: axShadow(4),
                            )
                          : null,
                    ),
                  ),
                ),
              );
            }).toList(),
          ),
        ),
      ),
      actions: [
        Button(
          onPressed: widget.onClose,
          child: Text(s.close),
        ),
      ],
    );
  }
}
