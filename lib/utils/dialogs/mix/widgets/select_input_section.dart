import 'package:fluent_ui/fluent_ui.dart';

import '../../mix/utils/select_input_controller.dart';

class SelectItem {
  final String value;
  final String title;
  final IconData icon;
  final bool isHeader;

  const SelectItem({
    required this.value,
    required this.title,
    required this.icon,
    this.isHeader = false,
  });

  const SelectItem.header({
    required this.value,
    required this.title,
  }) : icon = FluentIcons.status_circle_inner,
       isHeader = true;
}

class SelectInputSection extends StatefulWidget {
  final String title;
  final String defaultValue;
  final List<SelectItem> Function(BuildContext) items;
  final SelectInputController? controller;

  const SelectInputSection({
    required this.title,
    required this.defaultValue,
    required this.items,
    this.controller,
    super.key,
  });

  @override
  State<SelectInputSection> createState() => _SelectInputSectionState();
}

class _SelectInputSectionState extends State<SelectInputSection> {
  late final SelectInputController _controller;

  @override
  void initState() {
    super.initState();

    _controller =
        widget.controller ?? SelectInputController(widget.defaultValue);
    _controller.addListener(_onControllerChanged);
  }

  void _onControllerChanged() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _controller.removeListener(_onControllerChanged);
    if (widget.controller == null) {
      _controller.dispose();
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final resolvedItems = widget.items(context);
    final headerValues = resolvedItems
        .where((item) => item.isHeader)
        .map((item) => item.value)
        .toSet();
    final selectableValues = resolvedItems
        .where((item) => !item.isHeader)
        .map((item) => item.value)
        .toSet();
    final currentValue = _controller.selectedValue;
    final effectiveValue =
        currentValue != null && selectableValues.contains(currentValue)
        ? currentValue
        : (selectableValues.contains(widget.defaultValue)
              ? widget.defaultValue
              : null);

    return LayoutBuilder(
      builder: (context, constraint) {
        final itemWidth = (constraint.maxWidth - 48).clamp(
          0.0,
          double.infinity,
        );
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(widget.title, overflow: TextOverflow.ellipsis),
            const SizedBox(height: 4),
            Row(
              children: [
                Expanded(
                  child: ComboBox<String>(
                    value: effectiveValue,
                    items: resolvedItems.map<ComboBoxItem<String>>((item) {
                      if (item.isHeader) {
                        return ComboBoxItem<String>(
                          value: item.value,
                          enabled: false,
                          child: SizedBox(
                            width: itemWidth,
                            child: Text(
                              item.title,
                              style: theme.typography.caption?.copyWith(
                                color: theme.resources.textFillColorSecondary,
                                fontWeight: FontWeight.w600,
                              ),
                              textAlign: TextAlign.start,
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                        );
                      }
                      return ComboBoxItem<String>(
                        value: item.value,
                        child: constraint.maxWidth > 140
                            ? SizedBox(
                                width: itemWidth,
                                child: Row(
                                  children: [
                                    Icon(item.icon, size: 18),
                                    const SizedBox(width: 8),
                                    Expanded(
                                      child: Text(
                                        item.title,
                                        textAlign: TextAlign.start,
                                        overflow: TextOverflow.ellipsis,
                                      ),
                                    ),
                                  ],
                                ),
                              )
                            : SizedBox(
                                width: itemWidth,
                                child: Text(
                                  item.title,
                                  textAlign: TextAlign.start,
                                  overflow: TextOverflow.ellipsis,
                                ),
                              ),
                      );
                    }).toList(),
                    onChanged: (value) {
                      if (value == null || headerValues.contains(value)) return;
                      setState(() {
                        _controller.selectedValue = value;
                      });
                    },
                  ),
                ),
              ],
            ),
            const SizedBox(height: 12),
          ],
        );
      },
    );
  }
}
