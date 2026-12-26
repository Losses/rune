import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/l10n.dart';
import '../../bindings/bindings.dart';
import '../../utils/query_list.dart';
import '../../utils/queries_has_recommendation.dart';
import '../../widgets/no_items.dart';
import '../../widgets/ax_pressure.dart';
import '../../widgets/smooth_horizontal_scroll.dart';
import '../../widgets/track_list/utils/internal_media_file.dart';

import '../ax_reveal/ax_reveal.dart';
import '../navigation_bar/page_content_frame.dart';
import '../start_screen/managed_start_screen_item.dart';
import '../start_screen/stacked_layout.dart';

import 'large_screen_track_list_item.dart';

/// The height of a tile of the large track list, and how many times narrower
/// than wide it is.
const double largeTrackListCellSize = 64;
const double largeTrackListGapSize = 8;
const double largeTrackListRatio = 1 / 4;

/// The width of one tile of the large track list.
const double largeTrackListTileWidth =
    largeTrackListCellSize / largeTrackListRatio;

/// The padding the list adds to the right of its last column, over what a
/// scrolling list takes from its page.
const double largeTrackListRightPlus = 12;

/// Computes the row count and exact grid height for a horizontal large track
/// list that fits inside [availableHeight].
({int rows, double gridHeight}) computeLargeScreenTrackListGrid(
  double availableHeight, {
  double cellSize = largeTrackListCellSize,
  double gapSize = largeTrackListGapSize,
}) {
  final int rows = math.max(
    1,
    ((availableHeight + gapSize) / (cellSize + gapSize)).floor(),
  );
  final double gridHeight = rows * (cellSize + gapSize) - gapSize;
  return (rows: rows, gridHeight: gridHeight);
}

Widget _buildLargeScreenTrackListItem({
  required int index,
  required int rows,
  required InternalMediaFile? Function(int) getItem,
  required QueryList queries,
  required PlaybackMode? mode,
  required bool isAlbumQuery,
  required bool solidBackground,
}) {
  final item = getItem(index);

  // A track that has not loaded leaves its tile blank.
  if (item == null) return const SizedBox.shrink();

  final int row = index % rows;
  final int column = index ~/ rows;

  return ManagedStartScreenItem(
    groupId: 0,
    row: row,
    column: column,
    width: largeTrackListCellSize / largeTrackListRatio,
    height: largeTrackListCellSize,
    child: AxPressure(
      child: AxReveal0(
        child: LargeScreenTrackListItem(
          index: index,
          item: item,
          queries: queries,
          fallbackFileIds: const [],
          coverArtPath: item.coverArtPath,
          mode: mode,
          isAlbumQuery: isAlbumQuery,
          position: index,
          reloadData: () {},
          solidBackground: solidBackground,
        ),
      ),
    ),
  );
}

/// Sliver variant of [LargeScreenTrackList] for embedding inside an outer
/// horizontal [CustomScrollView] so multiple sections share a single scroll
/// container and scrollbar.
class LargeScreenTrackListSliver extends StatelessWidget {
  final int totalCount;
  final InternalMediaFile? Function(int) getItem;
  final QueryList queries;
  final PlaybackMode? mode;
  final VoidCallback reloadData;
  final bool underTitle;

  /// Total height of the outer horizontal viewport.
  final double viewportHeight;

  /// Height allocated to the track grid itself (excluding section header and
  /// outer scrollbar gutter).
  final double availableHeight;

  /// Distance from the top of the viewport to the top of the track grid.
  final double topOffset;

  final double startPadding;
  final double endPadding;

  const LargeScreenTrackListSliver({
    super.key,
    required this.totalCount,
    required this.getItem,
    required this.queries,
    required this.mode,
    required this.reloadData,
    required this.viewportHeight,
    required this.availableHeight,
    this.topOffset = 0,
    this.startPadding = 0,
    this.endPadding = largeTrackListRightPlus,
    this.underTitle = false,
  });

  @override
  Widget build(BuildContext context) {
    final isAlbumQuery = QueryList.computeIsAlbumQuery(queries);
    final effectiveTop = math.min(
      math.max(0.0, topOffset),
      math.max(0.0, viewportHeight),
    );
    final remainingHeight = math.max(0.0, viewportHeight - effectiveTop);
    if (remainingHeight <= 0.0) {
      return const SliverToBoxAdapter(child: SizedBox.shrink());
    }
    final grid = computeLargeScreenTrackListGrid(math.max(0.0, availableHeight));
    final effectiveGridHeight = math.min(grid.gridHeight, remainingHeight);
    final bottomPadding = math.max(0.0, remainingHeight - effectiveGridHeight);

    if (totalCount == 0) {
      final hasRecommendation = queriesHasRecommendation(queries);
      return SliverPadding(
        padding: EdgeInsetsDirectional.only(
          start: startPadding,
          top: effectiveTop,
          end: endPadding,
          bottom: bottomPadding,
        ),
        sliver: SliverToBoxAdapter(
          child: SizedBox(
            height: effectiveGridHeight,
            child: Center(
              child: NoItems(
                title: S.of(context).noTracksFound,
                hasRecommendation: hasRecommendation,
                reloadData: reloadData,
              ),
            ),
          ),
        ),
      );
    }

    return SliverPadding(
      padding: EdgeInsetsDirectional.only(
        start: startPadding,
        top: effectiveTop,
        end: endPadding,
        bottom: bottomPadding,
      ),
      sliver: SliverGrid(
        gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
          crossAxisCount: grid.rows,
          mainAxisSpacing: largeTrackListGapSize,
          crossAxisSpacing: largeTrackListGapSize,
          childAspectRatio: largeTrackListRatio,
        ),
        delegate: SliverChildBuilderDelegate(
          (context, index) => _buildLargeScreenTrackListItem(
            index: index,
            rows: grid.rows,
            getItem: getItem,
            queries: queries,
            mode: mode,
            isAlbumQuery: isAlbumQuery,
            solidBackground: underTitle,
          ),
          childCount: totalCount,
        ),
      ),
    );
  }
}

class LargeScreenTrackList extends StatelessWidget {
  final int totalCount;
  final InternalMediaFile? Function(int) getItem;
  final QueryList queries;
  final PlaybackMode? mode;
  /// Lists the tracks again, after a scan started from the empty list.
  final VoidCallback reloadData;

  /// Set when the list is the child of a [StartGroupStackedLayout], which
  /// already pads its child. The list then adds no padding above and none to
  /// the left of its first column.
  final bool underTitle;

  const LargeScreenTrackList({
    super.key,
    required this.totalCount,
    required this.getItem,
    required this.queries,
    required this.mode,
    required this.reloadData,
    this.underTitle = false,
  });

  @override
  Widget build(BuildContext context) {
    final isAlbumQuery = QueryList.computeIsAlbumQuery(queries);

    return Padding(
      padding: underTitle
          ? const EdgeInsets.only(bottom: 12)
          : const EdgeInsets.symmetric(vertical: 12),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final double scrollbarGutter = desktopScrollbarGutterFor();
          final double availableHeight = math.max(
            0.0,
            constraints.maxHeight - scrollbarGutter,
          );

          final grid = computeLargeScreenTrackListGrid(availableHeight);
          final double finalHeight = math.min(
            grid.gridHeight + scrollbarGutter,
            constraints.maxHeight,
          );

          final hasRecommendation = queriesHasRecommendation(queries);

          if (totalCount == 0) {
            // Without the grid, no scroll view would use a scrollbar's
            // controller.
            return SizedBox(
              height: finalHeight,
              child: Center(
                child: NoItems(
                  title: S.of(context).noTracksFound,
                  hasRecommendation: hasRecommendation,
                  reloadData: reloadData,
                ),
              ),
            );
          }

          return SmoothHorizontalScroll(
            builder: (context, scrollController) => Scrollbar(
              controller: scrollController,
              thumbVisibility: true,
              child: SizedBox(
                height: finalHeight,
                child: GridView.builder(
                  padding: getScrollContainerPadding(
                    context,
                    leftPlus: underTitle ? 0 : 12,
                    rightPlus: largeTrackListRightPlus,
                    bottomPlus: scrollbarGutter,
                  ),
                  scrollDirection: Axis.horizontal,
                  controller: scrollController,
                  gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                    crossAxisCount: grid.rows,
                    mainAxisSpacing: largeTrackListGapSize,
                    crossAxisSpacing: largeTrackListGapSize,
                    childAspectRatio: largeTrackListRatio,
                  ),
                  itemCount: totalCount,
                  itemBuilder: (context, index) =>
                      _buildLargeScreenTrackListItem(
                        index: index,
                        rows: grid.rows,
                        getItem: getItem,
                        queries: queries,
                        mode: mode,
                        isAlbumQuery: isAlbumQuery,
                        solidBackground: underTitle,
                      ),
                ),
              ),
            ),
          );
        },
      ),
    );
  }
}
