import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../providers/library_home.dart';
import '../../../screens/settings_library_home/constants/library_home_items.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../widgets/pointer_adaptive_reorderable_list.dart';

Future<void> showLibraryHomeDialog(BuildContext context) async {
  await $showModal<void>(
    context,
    (context, close) => _LibraryHomeDialog(onClose: () => close(null)),
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class _LibraryHomeDialog extends StatelessWidget {
  const _LibraryHomeDialog({required this.onClose});

  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final libraryHome = context.watch<LibraryHomeProvider>();

    return ContentDialog(
      title: Text(s.home),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 420),
        child: SingleChildScrollView(
          child: SizedBox(
            width: double.maxFinite,
            child: PointerAdaptiveReorderableList(
              onReorder: libraryHome.reorder,
              children: libraryHome.entries.map((item) {
                final isDisabled = item.setting is LibraryHomeSettingDisabled;
                final disabledColor = theme.resources.textFillColorDisabled;

                return Padding(
                  key: ValueKey(item.domain),
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 10,
                      vertical: 8,
                    ),
                    decoration: BoxDecoration(
                      color: theme.resources.cardBackgroundFillColorDefault,
                      borderRadius: BorderRadius.circular(4),
                      border: Border.all(
                        color: theme.resources.cardStrokeColorDefault,
                      ),
                    ),
                    child: Row(
                      children: [
                        Icon(
                          item.definition.icon(context),
                          size: 18,
                          color: isDisabled ? disabledColor : null,
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            item.definition.titleBuilder(context),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: isDisabled
                                ? TextStyle(color: disabledColor)
                                : null,
                          ),
                        ),
                        const SizedBox(width: 8),
                        ComboBox<LibraryHomeSetting>(
                          value: item.setting,
                          items: item.definition
                              .optionBuilder(context)
                              .map(
                                (option) => ComboBoxItem<LibraryHomeSetting>(
                                  value: option.$2,
                                  child: Text(option.$1),
                                ),
                              )
                              .toList(),
                          onChanged: (newValue) {
                            if (newValue != null) {
                              libraryHome.updateEntryValue(
                                item.domain,
                                newValue,
                              );
                            }
                          },
                        ),
                        const SizedBox(width: 6),
                        Icon(
                          Symbols.drag_indicator,
                          size: 18,
                          color: theme.resources.textFillColorSecondary,
                        ),
                      ],
                    ),
                  ),
                );
              }).toList(),
            ),
          ),
        ),
      ),
      actions: [
        Button(
          onPressed: onClose,
          child: Text(s.close),
        ),
      ],
    );
  }
}
