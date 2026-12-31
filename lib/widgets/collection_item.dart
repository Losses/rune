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
import 'tile/constants/image_memory_manager.dart';
import 'tile/flip_tile.dart';
import 'tile/utils/sorted_cover_paths.dart';
import 'ax_reveal/ax_reveal.dart';
import 'ax_reveal/utils/reveal_config.dart';
import 'start_screen/utils/internal_collection.dart';

/// Deduplicates cover paths the same way [CollectionItem] does before passing
/// them to [FlipTile].
List<String> _filterDuplicateCoverPaths(List<String> input) {
  final seen = <String>{};
  var blankCount = 0;
  final result = <String>[];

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

/// Pre-warms the initial visible cover images for [collections] at the exact
/// square pixel size used by [FlipTile] / [FastFlipCoverGrid]. Bounded to
/// [maxPaths] unique decodes so large libraries do not flood the decode queue.
void prewarmCollectionCovers(
  Iterable<InternalCollection> collections, {
  required double pixelRatio,
  int maxPaths = 36,
}) {
  if (maxPaths <= 0) return;
  final ratioScale = pixelRatio.ceil();
  var scheduled = 0;

  for (final collection in collections) {
    if (scheduled >= maxPaths) break;
    final paths = _filterDuplicateCoverPaths(
      sortedCoverArtPaths(collection.coverArtMap),
    );
    if (paths.isEmpty) continue;

    final gridCount = paths.length < 4
        ? 1
        : paths.length < 9
            ? 2
            : 3;
    final cellSize = (120 / gridCount).ceil() * ratioScale;
    final faceSlots = gridCount * gridCount;
    var takenFromCollection = 0;

    for (final path in paths) {
      if (scheduled >= maxPaths || takenFromCollection >= faceSlots) break;
      if (path.trim().isEmpty) continue;
      imageMemoryManager.prewarm(path, cellSize);
      scheduled++;
      takenFromCollection++;
    }
  }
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

  List<String> filterDuplicates(List<String> input) {
    Set<String> seen = {};
    int blankCount = 0;
    List<String> result = [];

    for (var item in input) {
      if (item.trim().isEmpty) {
        if (blankCount < 5) {
          result.add(item);
          blankCount++;
        }
      } else if (!seen.contains(item)) {
        seen.add(item);
        result.add(item);
      }
    }

    return result;
  }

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
