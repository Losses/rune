import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_boring_avatars/flutter_boring_avatars.dart';

import '../utils/playing_item.dart';
import '../utils/format_mix_name.dart';
import '../utils/execute_middle_click_action.dart';
import '../utils/api/operate_playback_with_mix_query.dart';
import '../utils/router/navigation.dart';
import '../utils/router/router_aware_flyout_controller.dart';
import '../utils/router/router_name.dart';
import '../utils/router/query_tracks_parameter.dart';
import '../utils/context_menu/track_item_context_menu.dart';
import '../utils/context_menu/collection_item_context_menu.dart';
import '../bindings/bindings.dart';

import 'ax_pressure.dart';
import 'context_menu_wrapper.dart';
import 'tile/fast_flip_cover_grid.dart';
import 'tile/flip_tile.dart';
import 'tile/utils/image_memory_manager.dart';
import 'tile/utils/sorted_cover_paths.dart';
import 'ax_reveal/ax_reveal.dart';
import 'ax_reveal/utils/reveal_config.dart';
import 'start_screen/utils/internal_collection.dart';

/// Filters duplicate cover paths while preserving up to five blank slots,
/// matching the exact list passed from [CollectionItem] to [FlipTile].
List<String> filterDuplicateCoverPaths(List<String> input) {
  final Set<String> seen = {};
  int blankCount = 0;
  final List<String> result = [];

  for (final item in input) {
    if (item.trim().isEmpty) {
      if (blankCount < 5) {
        result.add(item);
        blankCount++;
      }
    } else if (seen.add(item)) {
      result.add(item);
    }
  }

  return result;
}

/// Schedules idle, frame-budget-paced prewarming for visible collection covers
/// using the exact pixel size key computed by [FastFlipCoverGrid] inside
/// [FlipTile].
void prewarmCollectionCovers(
  Iterable<InternalCollection> collections, {
  required Object token,
  required double devicePixelRatio,
  int maxCovers = 24,
  int maxPerFrame = 2,
  int maxActiveForPrewarm = 2,
}) {
  if (maxCovers <= 0) {
    ImageMemoryManager().cancelPrewarm(token);
    return;
  }

  final seen = <({String path, int size})>{};
  final requests = <({String path, int size})>[];

  for (final collection in collections) {
    if (requests.length >= maxCovers) break;
    final filteredPaths = filterDuplicateCoverPaths(
      sortedCoverArtPaths(collection.coverArtMap),
    );
    if (filteredPaths.isEmpty) continue;

    final gridCount = FastFlipCoverGrid.gridCountForPathCount(
      filteredPaths.length,
    );
    final targetSize = FastFlipCoverGrid.targetPixelSize(
      size: FlipTile.coverSize,
      gridCount: gridCount,
      devicePixelRatio: devicePixelRatio,
    );

    final cellsToWarm = gridCount * gridCount;
    var warmedForCollection = 0;
    for (final path in filteredPaths) {
      if (requests.length >= maxCovers || warmedForCollection >= cellsToWarm) {
        break;
      }
      if (path.trim().isEmpty) continue;
      final request = (path: path, size: targetSize);
      if (seen.add(request)) {
        requests.add(request);
        warmedForCollection++;
      }
    }
  }

  ImageMemoryManager().schedulePrewarm(
    requests,
    token: token,
    maxPerFrame: maxPerFrame,
    maxActiveForPrewarm: maxActiveForPrewarm,
  );
}

class CollectionItem extends StatefulWidget {
  final InternalCollection collection;
  final CollectionType collectionType;
  final VoidCallback refreshList;

  const CollectionItem({
    super.key,
    required this.collection,
    required this.collectionType,
    required this.refreshList,
  });

  @override
  State<CollectionItem> createState() => _CollectionItemState();
}

class _CollectionItemState extends State<CollectionItem> {
  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();

  @override
  dispose() {
    super.dispose();
    _contextController.dispose();
  }

  List<String> filterDuplicates(List<String> input) =>
      filterDuplicateCoverPaths(input);

  @override
  Widget build(BuildContext context) {
    final displayName = formatCollectionDisplayName(
      context,
      widget.collection.name,
      collectionType: widget.collectionType,
    );

    return AxPressure(
      child: AxReveal0(
        child: ContextMenuWrapper(
          contextAttachKey: _contextAttachKey,
          contextController: _contextController,
          onMiddleClick: (_) {
            executeMiddleClickAction(
              context,
              widget.collectionType,
              widget.collection.id,
            );
          },
          onContextMenu: (position) {
            if (widget.collectionType != CollectionType.track) {
              openCollectionItemContextMenu(
                position,
                context,
                _contextAttachKey,
                _contextController,
                widget.collectionType,
                widget.collection.id,
                displayName,
                widget.refreshList,
                widget.collection.readonly,
              );
            } else {
              openTrackItemContextMenu(
                position,
                context,
                _contextAttachKey,
                _contextController,
                null,
                widget.collection.id,
                null,
                widget.refreshList,
              );
            }
          },
          child: FlipTile(
            name: displayName,
            paths: filterDuplicates(
              sortedCoverArtPaths(widget.collection.coverArtMap),
            ),
            emptyTileType: BoringAvatarType.bauhaus,
            onPressed: () {
              if (widget.collectionType != CollectionType.track) {
                $push(
                  '/${collectionTypeToRouterName(widget.collectionType)}/detail',
                  arguments: QueryTracksParameter(
                    widget.collection.id,
                    displayName,
                  ),
                );
              } else {
                safeOperatePlaybackWithMixQuery(
                  context: context,
                  queries: widget.collection.queries,
                  playbackMode: null,
                  hintPosition: 0,
                  initialPlaybackId: widget.collection.id,
                  instantlyPlay: true,
                  operateMode: PlaylistOperateMode.replace,
                  fallbackPlayingItems: widget.collection.queries
                      .map((x) => int.parse(x.$2))
                      .map(PlayingItem.inLibrary)
                      .toList(),
                );
              }
            },
          ),
        ),
      ),
    );
  }
}

final defaultLightRevealConfig =
    RevealConfig(borderRadius: BorderRadius.circular(4.0));
final defaultDarkRevealConfig = RevealConfig(
  borderRadius: BorderRadius.circular(4.0),
  borderColor: Colors.black,
  hoverLightColor: Colors.black,
  pressAnimationColor: Colors.black,
);
