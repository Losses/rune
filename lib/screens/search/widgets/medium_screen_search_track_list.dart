import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../screens/search/widgets/search_card.dart';
import '../../../bindings/bindings.dart';
import '../../../widgets/navigation_bar/page_content_frame.dart';
import '../../../widgets/start_screen/managed_start_screen_item.dart';

class MediumScreenSearchTrackList extends StatelessWidget {
  final Map<CollectionType, List<SearchCard>> items;
  final ScrollController? controller;
  final EdgeInsetsGeometry? padding;
  final ScrollViewKeyboardDismissBehavior keyboardDismissBehavior;

  const MediumScreenSearchTrackList({
    super.key,
    required this.items,
    this.controller,
    this.padding,
    this.keyboardDismissBehavior = ScrollViewKeyboardDismissBehavior.onDrag,
  });

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final sections =
        <(CollectionType, String, int)>[
          (CollectionType.artist, s.artists, 0),
          (CollectionType.album, s.albums, 1),
          (CollectionType.playlist, s.playlists, 2),
          (CollectionType.genre, s.genres, 4),
          (CollectionType.track, s.tracks, 3),
        ];

    return LayoutBuilder(
      builder: (context, constraints) {
        const double gapSize = 8;
        const double cellSize = 200;
        const double ratio = 4 / 1;

        final availableWidth = max(constraints.maxWidth - 64, 0.0);
        final int rows = max(
          (availableWidth / (cellSize + gapSize)).floor(),
          1,
        );
        final verticalSectionPadding = getScrollContainerPadding(
          context,
          left: false,
          right: false,
        );
        final outerPadding = (padding ?? EdgeInsets.zero).add(
          const EdgeInsets.symmetric(horizontal: 32),
        );

        final slivers = <Widget>[];
        for (final (collectionType, title, groupId) in sections) {
          final sectionItems = items[collectionType];
          if (sectionItems == null || sectionItems.isEmpty) continue;

          slivers.add(
            SliverPadding(
              padding: outerPadding,
              sliver: SliverToBoxAdapter(
                child: SearchListSectionTitle(text: title),
              ),
            ),
          );
          slivers.add(
            SliverPadding(
              padding: outerPadding.add(verticalSectionPadding),
              sliver: SliverGrid(
                gridDelegate: SliverGridDelegateWithFixedCrossAxisCount(
                  crossAxisCount: rows,
                  mainAxisSpacing: gapSize,
                  crossAxisSpacing: gapSize,
                  childAspectRatio: ratio,
                ),
                delegate: SliverChildBuilderDelegate(
                  (context, index) {
                    final int row = index % rows;
                    final int column = index ~/ rows;
                    final key = '${collectionType.toString()}-$row:$column';

                    return SearchCardCellSize(
                      size: cellSize / ratio,
                      child: ManagedStartScreenItem(
                        key: Key(key),
                        prefix: collectionType.toString(),
                        groupId: groupId,
                        row: row,
                        column: column,
                        width: cellSize / ratio,
                        height: cellSize,
                        child: sectionItems[index],
                      ),
                    );
                  },
                  childCount: sectionItems.length,
                ),
              ),
            ),
          );
        }

        return CustomScrollView(
          controller: controller,
          keyboardDismissBehavior: keyboardDismissBehavior,
          slivers: slivers,
        );
      },
    );
  }
}

class SearchListSectionTitle extends StatelessWidget {
  final String text;

  const SearchListSectionTitle({
    super.key,
    required this.text,
  });

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;

    return Padding(
      padding: const EdgeInsets.fromLTRB(0, 16, 0, 4),
      child: Text(text, style: typography.bodyLarge),
    );
  }
}
