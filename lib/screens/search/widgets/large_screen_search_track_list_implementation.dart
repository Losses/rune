import 'package:fluent_ui/fluent_ui.dart';

import '../../../widgets/navigation_bar/page_content_frame.dart';
import '../../../widgets/start_screen/managed_start_screen_item.dart';
import '../../../bindings/bindings.dart';

import './search_card.dart';

const List<SearchCard> defaultList = [];

class LargeScreenSearchTrackListImplementation extends StatelessWidget {
  final int rows;
  final double ratio;
  final double gapSize;
  final double cellSize;
  final CollectionType collectionType;
  final List<SearchCard>? items;
  final int groupId;

  /// Null where the grid is the page's scroll view. Where it sits in one with
  /// other groups, a drag that starts on a card must reach that one, so the
  /// grid takes [NeverScrollableScrollPhysics].
  final ScrollPhysics? physics;

  /// Only enable when embedded inside an unbounded scroll view (e.g. a
  /// [Column] within a [SingleChildScrollView]).
  final bool shrinkWrap;

  const LargeScreenSearchTrackListImplementation({
    super.key,
    required this.rows,
    required this.ratio,
    required this.gapSize,
    required this.cellSize,
    required this.collectionType,
    required this.items,
    required this.groupId,
    this.physics,
    this.shrinkWrap = false,
  });

  @override
  Widget build(BuildContext context) {
    final resolvedItems = items ?? defaultList;
    return SearchCardCellSize(
      size: cellSize / ratio,
      child: GridView.builder(
        shrinkWrap: shrinkWrap,
        physics: physics,
        keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
        gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
          crossAxisCount: rows,
          mainAxisSpacing: gapSize,
          crossAxisSpacing: gapSize,
          childAspectRatio: ratio,
        ),
        padding: getScrollContainerPadding(
          context,
          left: false,
          right: false,
        ),
        itemCount: resolvedItems.length,
        itemBuilder: (context, index) {
          final int row = index % rows;
          final int column = index ~/ rows;
          final key = '${collectionType.toString()}-$row:$column';

          return ManagedStartScreenItem(
            key: Key(key),
            prefix: collectionType.toString(),
            groupId: groupId,
            row: row,
            column: column,
            width: cellSize / ratio,
            height: cellSize,
            child: resolvedItems[index],
          );
        },
      ),
    );
  }
}
