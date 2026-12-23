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
    contentScrolls: true,
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

/// The row width under which the drop-down goes under the title. A dialog
/// 320 wide leaves its rows 258, so only narrower dialogs change.
const double _compactRowWidth = 258;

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
                    child: LayoutBuilder(
                      builder: (context, constraints) {
                        final compact = constraints.maxWidth < _compactRowWidth;
                        // One tree for both layouts: a drop-down that is open
                        // while the window changes must not be unmounted.
                        return Row(
                          children: [
                            Expanded(
                              child: Flex(
                                direction: compact
                                    ? Axis.vertical
                                    : Axis.horizontal,
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: compact
                                    ? CrossAxisAlignment.stretch
                                    : CrossAxisAlignment.center,
                                children: [
                                  Expanded(
                                    flex: compact ? 0 : 1,
                                    child: Row(
                                      children: [
                                        Icon(
                                          item.definition.icon(context),
                                          size: 18,
                                          color: isDisabled
                                              ? disabledColor
                                              : null,
                                        ),
                                        const SizedBox(width: 8),
                                        Expanded(
                                          child: Text(
                                            item.definition.titleBuilder(
                                              context,
                                            ),
                                            maxLines: 1,
                                            overflow: TextOverflow.ellipsis,
                                            style: isDisabled
                                                ? TextStyle(
                                                    color: disabledColor,
                                                  )
                                                : null,
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                  const SizedBox.square(dimension: 8),
                                  ComboBox<LibraryHomeSetting>(
                                    isExpanded: compact,
                                    value: item.setting,
                                    items: item.definition
                                        .optionBuilder(context)
                                        .map(
                                          (option) =>
                                              ComboBoxItem<LibraryHomeSetting>(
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
                                ],
                              ),
                            ),
                            const SizedBox(width: 6),
                            Icon(
                              Symbols.drag_indicator,
                              size: 18,
                              color: theme.resources.textFillColorSecondary,
                            ),
                          ],
                        );
                      },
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
