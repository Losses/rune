import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/query_list.dart';
import '../../utils/queries_has_recommendation.dart';
import '../../widgets/no_items.dart';
import '../../widgets/ax_pressure.dart';
import '../../widgets/turntile/managed_turntile_screen_item.dart';
import '../../widgets/track_list/small_screen_track_list_item.dart';
import '../../widgets/track_list/utils/internal_media_file.dart';
import '../../utils/l10n.dart';
import '../../bindings/bindings.dart';

import '../navigation_bar/page_content_frame.dart';

class SmallScreenTrackList extends StatefulWidget {
  final int totalCount;
  final InternalMediaFile? Function(int) getItem;
  final QueryList queries;
  final PlaybackMode? mode;

  /// Lists the tracks again, after a scan started from the empty list.
  final VoidCallback reloadData;

  /// Drawn as the list's first item, scrolling away with the tracks. It gets
  /// the width inside the list's own padding and pads itself, as a group of
  /// the turntile screen does, so the tracks are padded by 16 on both sides
  /// as the header is. A list with no tracks then shows only the header.
  final Widget? header;

  const SmallScreenTrackList({
    super.key,
    required this.totalCount,
    required this.getItem,
    required this.queries,
    required this.mode,
    required this.reloadData,
    this.header,
  });

  @override
  State<SmallScreenTrackList> createState() => _SmallScreenTrackListState();
}

class _SmallScreenTrackListState extends State<SmallScreenTrackList> {
  final ScrollController _scrollController = ScrollController();

  @override
  void dispose() {
    _scrollController.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final hasRecommendation = queriesHasRecommendation(widget.queries);

    if (widget.totalCount == 0 && widget.header == null) {
      return Center(
        child: NoItems(
          title: S.of(context).noTracksFound,
          hasRecommendation: hasRecommendation,
          reloadData: widget.reloadData,
        ),
      );
    }

    final header = widget.header;
    final basePadding = header == null
        ? getScrollContainerPadding(context, leftPlus: 16, rightPlus: 16)
        : getScrollContainerPadding(
            context,
            rightPlus: desktopScrollbarGutterFor(),
          );

    return Scrollbar(
      controller: _scrollController,
      thumbVisibility: true,
      child: CustomScrollView(
        controller: _scrollController,
        slivers: [
          if (header != null)
            SliverPadding(
              padding: EdgeInsets.fromLTRB(
                basePadding.left,
                basePadding.top,
                basePadding.right,
                widget.totalCount == 0 ? basePadding.bottom : 0,
              ),
              sliver: SliverToBoxAdapter(child: header),
            ),
          if (widget.totalCount > 0)
            SliverPadding(
              padding: header == null
                  ? basePadding
                  : EdgeInsets.fromLTRB(
                      basePadding.left + 16,
                      0,
                      basePadding.right + 16,
                      basePadding.bottom,
                    ),
              sliver: SliverPrototypeExtentList.builder(
                prototypeItem: const _SmallScreenTrackListRowPrototype(),
                itemCount: widget.totalCount,
                itemBuilder: (context, index) {
                  final item = widget.getItem(index);

                  // A track that has not loaded leaves its row blank.
                  if (item == null) return const SizedBox(height: 64);

                  return ManagedTurntileScreenItem(
                    groupId: 0,
                    row: index,
                    column: 1,
                    child: AxPressure(
                      child: SmallScreenTrackListItem(
                        index: index,
                        item: item,
                        queries: widget.queries,
                        fallbackFileIds: const [],
                        coverArtPath: item.coverArtPath,
                        mode: widget.mode,
                        position: index,
                        reloadData: () {},
                      ),
                    ),
                  );
                },
              ),
            ),
        ],
      ),
    );
  }
}

class _SmallScreenTrackListRowPrototype extends StatelessWidget {
  const _SmallScreenTrackListRowPrototype();

  @override
  Widget build(BuildContext context) {
    final typography = FluentTheme.of(context).typography;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 1),
      child: Row(
        children: [
          const SizedBox(width: 40, height: 40),
          Expanded(
            child: Padding(
              padding: const EdgeInsets.all(8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Text(
                    'M',
                    style: typography.bodyLarge,
                    overflow: TextOverflow.ellipsis,
                  ),
                  const SizedBox(height: 1),
                  Text(
                    'M',
                    style: typography.caption,
                    overflow: TextOverflow.ellipsis,
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
