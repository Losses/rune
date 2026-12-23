import '../../utils/api/request_failure.dart';
import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:very_good_infinite_list/very_good_infinite_list.dart';

import '../../config/animation.dart';
import '../../screens/collection/utils/is_user_generated.dart';
import '../../screens/collection/utils/collection_item_builder.dart';
import '../../screens/collection/utils/collection_data_provider.dart';
import '../../widgets/no_items.dart';
import '../../widgets/infinite_list_loading.dart';
import '../../widgets/smooth_horizontal_scroll.dart';
import '../../widgets/turntile/managed_turntile_screen_item.dart';
import '../../providers/responsive_providers.dart';
import '../../utils/l10n.dart';

import '../start_screen/utils/group.dart';
import '../start_screen/utils/internal_collection.dart';
import '../start_screen/providers/start_screen_layout_manager.dart';
import '../navigation_bar/page_content_frame.dart';

class BandScreen extends StatefulWidget {
  const BandScreen({super.key});

  @override
  BandScreenState createState() => BandScreenState();
}

class BandScreenState extends State<BandScreen> {
  final layoutManager = StartScreenLayoutManager();
  List<Group<InternalCollection>>? _cachedGroups;
  int _cachedGroupCount = -1;
  int _cachedTotalCount = -1;
  List<InternalCollection> _cachedFlattenItems = const [];

  List<InternalCollection> _flattenItems(
    List<Group<InternalCollection>> groups,
  ) {
    var totalCount = 0;
    for (final group in groups) {
      totalCount += group.items.length;
    }
    if (identical(groups, _cachedGroups) &&
        groups.length == _cachedGroupCount &&
        totalCount == _cachedTotalCount) {
      return _cachedFlattenItems;
    }
    final flattened = <InternalCollection>[
      for (final group in groups) ...group.items,
    ];
    _cachedGroups = groups;
    _cachedGroupCount = groups.length;
    _cachedTotalCount = totalCount;
    _cachedFlattenItems = flattened;
    return flattened;
  }

  @override
  void dispose() {
    super.dispose();
    layoutManager.dispose();
  }

  Future<void> _fetchData({bool retry = false}) async {
    if (!mounted) return;
    final data = Provider.of<CollectionDataProvider>(context, listen: false);
    if (data.pageError != null && !retry) return;
    await data.fetchData();
    if (!mounted || data.pageError != null) return;

    Timer(
      Duration(milliseconds: gridAnimationDelay),
      () => layoutManager.playAnimations(),
    );
  }

  @override
  Widget build(BuildContext context) {
    final data = Provider.of<CollectionDataProvider>(context);

    return ChangeNotifierProvider<StartScreenLayoutManager>.value(
      value: layoutManager,
      child: FutureBuilder<List<Group<InternalCollection>>>(
        future: data.summary,
        builder: (context, snapshot) {
          // A failed summary keeps its error while the next one loads, so the
          // spinner also waits for the items: those that stayed are shown.
          if (snapshot.connectionState == ConnectionState.waiting &&
              !snapshot.hasData &&
              data.items.isEmpty) {
            return const Center(
              child: ProgressRing(),
            );
          } else if (snapshot.hasError && data.items.isEmpty) {
            // Only with nothing on screen: a reload whose summary fails keeps
            // its items.
            return Center(child: Text(requestErrorText(S.of(context), snapshot.error!)));
          } else {
            final List<InternalCollection> flattenItems = _flattenItems(
              data.items,
            );

            return DeviceTypeBuilder(
              deviceType: const [
                DeviceType.band,
                DeviceType.belt,
                DeviceType.station,
                DeviceType.dock,
                DeviceType.tv
              ],
              builder: (context, deviceType) {
                if (deviceType == DeviceType.band ||
                    deviceType == DeviceType.belt) {
                  return SmoothHorizontalScroll(
                    builder: (context, controller) {
                      return buildList(
                        data,
                        deviceType,
                        flattenItems,
                        controller,
                      );
                    },
                  );
                } else {
                  return buildList(data, deviceType, flattenItems, null);
                }
              },
            );
          }
        },
      ),
    );
  }

  InfiniteList buildList(
    CollectionDataProvider data,
    DeviceType deviceType,
    List<InternalCollection> flattenItems,
    ScrollController? scrollController,
  ) {
    final pageError = data.pageError;

    final isUserGenerated = userGenerated(data.collectionType);
    final showEmptyDetail = emptyPageShowsDetail(context, data.collectionType);

    final direction =
        deviceType == DeviceType.band || deviceType == DeviceType.belt
            ? Axis.horizontal
            : Axis.vertical;

    return InfiniteList(
      scrollDirection: direction,
      scrollController: scrollController,
      itemCount: flattenItems.length,
      // Nothing is drawn at the end while the next page loads.
      loadingBuilder: (context) => flattenItems.isEmpty
          ? const InfiniteListLoading()
          : const SizedBox.shrink(),
      cacheExtent: lazyLoadCacheExtent(context, direction),
      centerLoading: true,
      centerEmpty: true,
      isLoading: data.isLoading,
      hasError: pageError != null,
      centerError: flattenItems.isEmpty,
      errorBuilder: (_) => InfiniteListRetry(
        error: pageError!,
        onRetry: () => _fetchData(retry: true),
      ),
      padding: getScrollContainerPadding(context),
      emptyBuilder: (context) => Center(
        child: data.initialized
            ? NoItems(
                title: S.of(context).noCollectionFound,
                hasRecommendation: false,
                reloadData: data.reloadData,
                userGenerated: isUserGenerated,
                showDetail: showEmptyDetail,
              )
            : Container(),
      ),
      onFetchData: _fetchData,
      hasReachedMax: data.isLastPage,
      itemBuilder: (context, index) {
        final item = flattenItems[index];
        return ManagedTurntileScreenItem(
          groupId: 0,
          row: index,
          column: 1,
          child: AspectRatio(
            aspectRatio: 1,
            child: Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: 2,
                vertical: 1,
              ),
              child: collectionItemBuilder(context, item),
            ),
          ),
        );
      },
    );
  }
}
