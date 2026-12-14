import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_boring_avatars/flutter_boring_avatars.dart';

import '../../../utils/format_mix_name.dart';
import '../../../utils/execute_middle_click_action.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/router/router_name.dart';
import '../../../utils/router/query_tracks_parameter.dart';
import '../../../utils/context_menu/collection_item_context_menu.dart';
import '../../../widgets/tile/flip_cover_grid.dart';
import '../../../widgets/tile/utils/sorted_cover_paths.dart';
import '../../../widgets/start_screen/utils/internal_collection.dart';
import '../../../screens/search/widgets/search_card.dart';
import '../../../bindings/bindings.dart';

class CollectionSearchItem extends SearchCard {
  final InternalCollection item;
  final CollectionType collectionType;
  final BoringAvatarType emptyTileType = BoringAvatarType.marble;

  const CollectionSearchItem({
    super.key,
    required super.index,
    required this.item,
    required this.collectionType,
  });

  @override
  CollectionSearchItemState createState() => CollectionSearchItemState();
}

class CollectionSearchItemState extends SearchCardState<CollectionSearchItem> {
  @override
  void onPressed(BuildContext context) {
    $push(
      '/${collectionTypeToRouterName(widget.collectionType)}/detail',
      arguments: QueryTracksParameter(getItemId(), getItemTitle()),
    );
  }

  @override
  void onContextMenu(BuildContext context, Offset position) {
    openCollectionItemContextMenu(
      position,
      context,
      contextAttachKey,
      contextController,
      widget.collectionType,
      getItemId(),
      widget.item.name,
    );
  }

  @override
  void onMiddleClick(BuildContext context, Offset position) {
    executeMiddleClickAction(
      context,
      widget.collectionType,
      widget.item.id,
    );
  }

  @override
  int getItemId() => widget.item.id;

  @override
  String getItemTitle() => formatCollectionDisplayName(
    context,
    widget.item.name,
    collectionType: widget.collectionType,
  );

  @override
  Widget buildLeadingWidget(double size) {
    return SizedBox(
      width: size,
      height: size,
      child: FlipCoverGrid(
        id: getItemTitle(),
        paths: sortedCoverArtPaths(widget.item.coverArtMap),
        emptyTileType: BoringAvatarType.bauhaus,
      ),
    );
  }
}
