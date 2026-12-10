import 'package:fluent_ui/fluent_ui.dart';

import '../../../chip_input/chip_input.dart';

class SearchChipInputSection<T> extends StatefulWidget {
  final String title;
  final Future<List<AutoSuggestBoxItem<T>>> Function() getInitResult;
  final Future<List<AutoSuggestBoxItem<T>>> Function(String) searchForItems;
  final ChipInputController<T>? controller;

  const SearchChipInputSection({
    super.key,
    this.controller,
    required this.title,
    required this.getInitResult,
    required this.searchForItems,
  });

  @override
  State<SearchChipInputSection<T>> createState() =>
      _SearchChipInputSectionState<T>();
}

class _SearchChipInputSectionState<T> extends State<SearchChipInputSection<T>> {
  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(widget.title),
        const SizedBox(height: 4),
        ChipInput<T>(
          controller: widget.controller,
          getInitResult: widget.getInitResult,
          searchFor: widget.searchForItems,
        ),
        const SizedBox(height: 12),
      ],
    );
  }
}
