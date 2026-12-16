import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/query_list.dart';
import '../../utils/format_time.dart';
import '../../utils/queries_has_recommendation.dart';
import '../../utils/execute_middle_click_action.dart';
import '../../utils/get_playlist_id_from_query_list.dart';
import '../../utils/api/operate_playback_with_mix_query.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../utils/context_menu/track_item_context_menu.dart';
import '../../widgets/no_items.dart';
import '../../widgets/ax_pressure.dart';
import '../../widgets/smooth_horizontal_scroll.dart';
import '../../widgets/tile/tile.dart';
import '../../widgets/turntile/managed_turntile_screen_item.dart';
import '../../widgets/track_list/utils/internal_media_file.dart';
import '../../bindings/bindings.dart';
import '../../providers/responsive_providers.dart';
import '../../utils/l10n.dart';

import '../context_menu_wrapper.dart';
import '../navigation_bar/page_content_frame.dart';
import '../tile/cover_art.dart';

class BandScreenTrackList extends StatelessWidget {
  final int totalCount;
  final InternalMediaFile? Function(int) getItem;
  final QueryList queries;
  final PlaybackMode? mode;

  /// Lists the tracks again, after a scan started from the empty list.
  final VoidCallback reloadData;

  /// Drawn as the list's first item, scrolling away with the tracks. A list
  /// with no tracks then shows only the header.
  final Widget? header;

  const BandScreenTrackList({
    super.key,
    required this.totalCount,
    required this.getItem,
    required this.queries,
    required this.mode,
    required this.reloadData,
    this.header,
  });

  @override
  Widget build(BuildContext context) {
    final hasRecommendation = queriesHasRecommendation(queries);

    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.belt,
        DeviceType.dock,
        DeviceType.tv,
      ],
      builder: (context, deviceType) {
        if (deviceType == DeviceType.band || deviceType == DeviceType.belt) {
          return SmoothHorizontalScroll(
            builder: (context, controller) {
              return buildList(context, hasRecommendation, controller);
            },
          );
        } else {
          return buildList(context, hasRecommendation, null);
        }
      },
    );
  }

  Widget buildList(
    BuildContext context,
    bool hasRecommendation,
    ScrollController? scrollController,
  ) {
    if (totalCount == 0 && header == null) {
      return Center(
        child: NoItems(
          title: S.of(context).noTracksFound,
          hasRecommendation: hasRecommendation,
          reloadData: reloadData,
        ),
      );
    }

    final padding = getScrollContainerPadding(context);
    final isHorizontal = scrollController != null;

    final listView = LayoutBuilder(
      builder: (context, constraints) {
        final itemExtent = isHorizontal
            ? (constraints.maxHeight - padding.vertical).clamp(
                0.0,
                double.infinity,
              )
            : (constraints.maxWidth - padding.horizontal).clamp(
                0.0,
                double.infinity,
              );

        return CustomScrollView(
          scrollDirection: isHorizontal ? Axis.horizontal : Axis.vertical,
          controller: scrollController,
          slivers: [
            if (header != null)
              SliverPadding(
                padding: EdgeInsets.only(
                  left: padding.left,
                  top: padding.top,
                  right: isHorizontal && totalCount > 0 ? 0 : padding.right,
                  bottom: !isHorizontal && totalCount > 0 ? 0 : padding.bottom,
                ),
                sliver: SliverToBoxAdapter(child: header),
              ),
            if (totalCount > 0)
              SliverPadding(
                padding: EdgeInsets.only(
                  left: isHorizontal && header != null ? 0 : padding.left,
                  top: !isHorizontal && header != null ? 0 : padding.top,
                  right: padding.right,
                  bottom: padding.bottom,
                ),
                sliver: SliverFixedExtentList.builder(
                  itemExtent: itemExtent,
                  itemCount: totalCount,
                  itemBuilder: (context, index) {
                    final item = getItem(index);

                    // A track that has not loaded leaves its place blank.
                    if (item == null) {
                      return const SizedBox(width: 64, height: 64);
                    }

                    return BandViewTrackItem(
                      index: index,
                      item: item,
                      queries: queries,
                      mode: mode,
                      position: index,
                    );
                  },
                ),
              ),
          ],
        );
      },
    );

    return Scrollbar(
      controller: scrollController,
      thumbVisibility: true,
      child: listView,
    );
  }
}

class BandViewTrackItem extends StatefulWidget {
  const BandViewTrackItem({
    super.key,
    required this.index,
    required this.item,
    required this.queries,
    required this.mode,
    required this.position,
  });

  final int index;
  final InternalMediaFile item;
  final QueryList queries;
  final PlaybackMode? mode;
  final int position;

  @override
  State<BandViewTrackItem> createState() => _BandViewTrackItemState();
}

class _BandViewTrackItemState extends State<BandViewTrackItem> {
  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();

  @override
  void dispose() {
    super.dispose();
    _contextController.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ManagedTurntileScreenItem(
      groupId: 0,
      row: widget.index,
      column: 1,
      child: AspectRatio(
        aspectRatio: 1,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 1),
          child: AxPressure(
            child: ContextMenuWrapper(
              contextAttachKey: _contextAttachKey,
              contextController: _contextController,
              onMiddleClick: (_) {
                if (!widget.item.canPlay) return;
                executeMiddleClickAction(
                  context,
                  CollectionType.track,
                  widget.item.id,
                );
              },
              onContextMenu: (position) {
                if (widget.item.audioAvailability ==
                    AudioAvailability.importPending) {
                  return;
                }
                final playlistId = getPlaylistIdFromQueryList(widget.queries);
                openTrackItemContextMenu(
                  position,
                  context,
                  _contextAttachKey,
                  _contextController,
                  widget.item.playlistOccurrenceId,
                  widget.item.id,
                  playlistId,
                  () {},
                );
              },
              child: Tile(
                onPressed: widget.item.canPlay
                    ? () {
                        safeOperatePlaybackWithMixQuery(
                          context: context,
                          queries: widget.queries,
                          playbackMode: widget.mode,
                          hintPosition: widget.index,
                          initialPlaybackId: widget.item.id,
                          operateMode: PlaylistOperateMode.replace,
                          instantlyPlay: true,
                          fallbackPlayingItems: const [],
                        );
                      }
                    : null,
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    CoverArt(
                      path: widget.item.coverArtPath,
                      hint: (
                        widget.item.album,
                        widget.item.artist,
                        'Total Time ${formatTime(widget.item.duration)}',
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
