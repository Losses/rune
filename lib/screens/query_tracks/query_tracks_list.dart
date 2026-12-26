import '../../utils/api/request_failure.dart';
import '../../utils/l10n.dart';
import '../../utils/logger.dart';
import '../../utils/dialogs/information/error.dart';
import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';

import '../../bindings/bindings.dart';
import '../../utils/query_list.dart';
import '../../utils/api/query_mix_tracks.dart';
import '../../utils/api/fetch_playlist_occurrences.dart';
import '../../utils/get_playlist_id_from_query_list.dart';
import '../../config/animation.dart';
import '../../widgets/belt_container.dart';
import '../../widgets/track_list/band_screen_track_list.dart';
import '../../widgets/track_list/large_screen_track_list.dart';
import '../../widgets/track_list/small_screen_track_list.dart';
import '../../widgets/track_list/utils/internal_media_file.dart';
import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';
import '../../widgets/start_screen/stacked_layout.dart';
import '../../providers/responsive_providers.dart';

/// Loads one page of a mix query. The production loader is [queryMixTracks].
typedef QueryTrackPageLoader = Future<List<InternalMediaFile>> Function(
  QueryList queries,
  int cursor,
  int pageSize,
);

/// Loads one page of a playlist's entries. The production loader is
/// [fetchPlaylistOccurrences].
typedef PlaylistPageLoader =
    Future<PlaylistOccurrencePage> Function(
      int playlistId,
      PlaylistOccurrenceCursor? after,
      int pageSize,
    );

class QueryTrackListView extends StatefulWidget {
  /// Number of tracks requested per page. Matches [TrackListView] so a single
  /// initial fetch fills a desktop viewport and stays within playlist backend
  /// limits (1..=128).
  static const int pageSize = 100;

  final QueryList queries;
  final StartScreenLayoutManager layoutManager;
  final PlaybackMode? mode;

  /// Fires when the library's content changes. Tests pass their own stream;
  /// it defaults to [LibraryContentChanged.rustSignalStream].
  final Stream<void>? contentChanged;

  /// Replaces how pages of a non-playlist query are loaded. Tests use it to
  /// drive the list without the native hub.
  final QueryTrackPageLoader loadMixPage;

  /// Replaces how pages of a playlist are loaded. Tests use it to drive the
  /// list without the native hub.
  final PlaylistPageLoader loadPlaylistPage;

  /// The layout to draw the tracks in instead of the one the window size
  /// picks, for a page that decides on its own.
  final DeviceType? layout;

  /// Set when the list is the child of a [StartGroupStackedLayout], which
  /// already pads its child. The large list then adds no padding above or to
  /// the left of its first column.
  final bool underTitle;

  /// Drawn as the first item of the small and the band lists, scrolling away
  /// with the tracks. It stays while the tracks load, and when they fail to,
  /// with the failure after it. The large list has no header.
  final Widget? header;

  /// When true, renders the large track list as a sliver suitable for
  /// embedding inside an outer horizontal [CustomScrollView].
  final bool asSliver;

  /// Total height of the outer horizontal viewport when [asSliver] is true.
  final double? sliverViewportHeight;

  /// Height allocated to the track grid when [asSliver] is true.
  final double? sliverAvailableHeight;

  /// Distance from the top of the viewport to the track grid when [asSliver]
  /// is true.
  final double sliverTopOffset;

  /// Leading padding before the first track column when [asSliver] is true.
  final double sliverStartPadding;

  /// Trailing padding after the last track column when [asSliver] is true.
  final double sliverEndPadding;

  const QueryTrackListView({
    super.key,
    required this.layoutManager,
    required this.queries,
    required this.mode,
    this.contentChanged,
    this.loadMixPage = queryMixTracks,
    this.loadPlaylistPage = fetchPlaylistOccurrences,
    this.layout,
    this.underTitle = false,
    this.header,
    this.asSliver = false,
    this.sliverViewportHeight,
    this.sliverAvailableHeight,
    this.sliverTopOffset = 0,
    this.sliverStartPadding = 0,
    this.sliverEndPadding = largeTrackListRightPlus,
  });

  @override
  QueryTrackListViewState createState() => QueryTrackListViewState();
}

class QueryTrackListViewState extends State<QueryTrackListView> {
  static const _pageSize = QueryTrackListView.pageSize;

  // How many tracks beyond one the list builds are loaded ahead of it, so a
  // track has arrived before its place scrolls into view.
  static const _loadAhead = _pageSize;

  int _totalCount = 0;
  final Map<int, InternalMediaFile> _loadedItems = {};
  final Set<int> _loadingIndices = {};
  // Later pages that failed. Rebuilds do not request them again, or a failure
  // that comes back at once would loop. A content change or new queries clear
  // them.
  final Set<int> _failedPages = {};
  final Map<int, PlaylistOccurrenceCursor?> _playlistCursors = {0: null};
  bool _isInitialized = false;
  bool _reloading = false;
  // Content changes that come while a reload runs make one more reload after
  // it, not one each.
  bool _reloadRunning = false;
  bool _reloadPending = false;
  // Whether this list's failure dialog is open, so that refreshes failing
  // while it is open add no second one.
  bool _showingFailure = false;
  // A failure the hub reported, or a request that got no answer in time.
  Object? _failure;
  bool _reachedEnd = false;
  int _generation = 0;
  Timer? _animationTimer;
  StreamSubscription? _contentSubscription;

  @override
  void initState() {
    super.initState();
    final changes =
        widget.contentChanged ??
        LibraryContentChanged.rustSignalStream.map<void>((_) {});
    _contentSubscription = changes.listen((_) {
      // Failed pages may load now that the library changed.
      _failedPages.clear();
      _requestReload();
    });
    _initializeData();
  }

  // Starts the listing over from an empty page, for the page's own refresh.
  void _restartListing() {
    _generation++;
    _animationTimer?.cancel();
    _animationTimer = null;
    _reloading = false;
    _loadedItems.clear();
    _playlistCursors
      ..clear()
      ..[0] = null;
    _loadingIndices.clear();
    _failedPages.clear();
    _reachedEnd = false;
    _totalCount = 0;
    setState(() {
      _isInitialized = false;
      _failure = null;
    });
    _initializeData();
  }

  @override
  void didUpdateWidget(covariant QueryTrackListView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.queries == widget.queries) return;
    _generation++;
    _animationTimer?.cancel();
    _animationTimer = null;
    _reloading = false;
    _loadedItems.clear();
    _loadingIndices.clear();
    _failedPages.clear();
    _playlistCursors
      ..clear()
      ..[0] = null;
    _reachedEnd = false;
    _totalCount = 0;
    _isInitialized = false;
    _failure = null;
    _initializeData();
  }

  // Playlist pages follow the cursors in [cursors], the list's own unless a
  // reload builds a new chain.
  Future<List<InternalMediaFile>> _fetchPage(
    int cursor, [
    Map<int, PlaylistOccurrenceCursor?>? cursors,
  ]) async {
    final playlistId = getPlaylistIdFromQueryList(widget.queries);
    if (playlistId == null) {
      return widget.loadMixPage(widget.queries, cursor, _pageSize);
    }
    final chain = cursors ?? _playlistCursors;
    if (!chain.containsKey(cursor)) {
      throw StateError('The preceding playlist page has not loaded');
    }
    final generation = _generation;
    final page = await widget.loadPlaylistPage(
      playlistId,
      chain[cursor],
      _pageSize,
    );
    if (mounted && generation == _generation && page.next != null) {
      chain[cursor + page.items.length] = page.next;
    }
    return page.items;
  }

  // Reloads now, or once more after the reload in flight, however many changes
  // arrive meanwhile.
  void _requestReload() {
    if (_reloadRunning) {
      _reloadPending = true;
      return;
    }
    unawaited(_runReload());
  }

  Future<void> _runReload() async {
    _reloadRunning = true;
    try {
      await _reloadInPlace();
    } finally {
      _reloadRunning = false;
    }
    if (_reloadPending && mounted) {
      _reloadPending = false;
      unawaited(_runReload());
    }
  }

  // Keeps the old list on screen until the fresh pages have all arrived, so a
  // scrolled list does not jump back to the start. If a page fails, the old
  // list and its cursors stay as they were.
  Future<void> _reloadInPlace() async {
    _generation++;
    final generation = _generation;
    _reloading = true;
    final furthest = _loadedItems.keys.fold<int>(-1, (a, b) => a > b ? a : b);
    // Playlist pages are chained by cursors, so they must be fetched in order,
    // into a new chain that replaces the old one once all have arrived.
    final cursors = <int, PlaylistOccurrenceCursor?>{0: null};
    final fresh = <int, InternalMediaFile>{};
    var reachedEnd = false;
    var totalCount = 0;
    try {
      var cursor = 0;
      while (true) {
        final newItems = await _fetchPage(cursor, cursors);
        if (!mounted || generation != _generation) return;
        for (var i = 0; i < newItems.length; i++) {
          fresh[cursor + i] = newItems[i];
        }
        final loadedCount = cursor + newItems.length;
        totalCount = loadedCount;
        if (newItems.length < _pageSize ||
            (getPlaylistIdFromQueryList(widget.queries) != null &&
                !cursors.containsKey(loadedCount))) {
          reachedEnd = true;
          break;
        }
        cursor = loadedCount;
        if (cursor > furthest) break;
      }
    } catch (error) {
      if (!mounted || generation != _generation) return;
      setState(() {
        // The new generation dropped the pages that were loading.
        _loadingIndices.clear();
        _isInitialized = true;
        _reloading = false;
      });
      _loadFailed(error);
      return;
    }
    setState(() {
      _loadedItems
        ..clear()
        ..addAll(fresh);
      _playlistCursors
        ..clear()
        ..addAll(cursors);
      _loadingIndices.clear();
      _reachedEnd = reachedEnd;
      _totalCount = totalCount;
      _isInitialized = true;
      _reloading = false;
      _failure = null;
    });
    if (_loadedItems.isNotEmpty) {
      _schedulePlayAnimations();
    }
  }

  // Decides what a failed load shows. Tracks already on the page stay and the
  // failure shows in the error dialog, one at a time; with none, the page
  // shows the failure. Only the list of the page shown opens the dialog: the
  // lists of the pages stacked under it fail together with it, and the user
  // needs the error once.
  void _loadFailed(Object error) {
    if (_loadedItems.isEmpty) {
      if (_shownFailure(error)) setState(() => _failure = error);
      return;
    }
    if (_showingFailure || ModalRoute.isCurrentOf(context) == false) return;
    _showingFailure = true;
    final s = S.of(context);
    showErrorDialog(
      context: context,
      title: s.unknownError,
      errorMessage: requestErrorText(s, error),
    ).whenComplete(() => _showingFailure = false);
  }

  void _schedulePlayAnimations() {
    _animationTimer?.cancel();
    final generation = _generation;
    // Wait until the frame that builds the grid has mounted and registered its
    // visible items before starting the entrance animation wave.
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted || generation != _generation) return;
      _animationTimer?.cancel();
      _animationTimer = Timer(
        Duration(milliseconds: gridAnimationDelay),
        () {
          if (!mounted || generation != _generation) return;
          widget.layoutManager.playAnimations();
        },
      );
    });
    SchedulerBinding.instance.ensureVisualUpdate();
  }

  Future<void> _initializeData() async {
    final generation = _generation;
    // Pre-load first page before marking as initialized
    await _loadPageForInitialization(0);
    if (!mounted || generation != _generation) return;
    setState(() {
      _isInitialized = true;
    });
    if (_loadedItems.isNotEmpty) {
      _schedulePlayAnimations();
    }
  }

  Future<void> _loadPageForInitialization(int cursor) async {
    final generation = _generation;
    if (_loadingIndices.contains(cursor) || _reachedEnd) return;

    _loadingIndices.add(cursor);

    try {
      final newItems = await _fetchPage(cursor);

      if (!mounted || generation != _generation) return;

      for (var i = 0; i < newItems.length; i++) {
        _loadedItems[cursor + i] = newItems[i];
      }
      _loadingIndices.remove(cursor);

      // Check if we've reached the end. Never inflate _totalCount with a
      // phantom page; pagination is driven by near-end prefetch and scroll
      // extent instead.
      final loadedCount = cursor + newItems.length;
      _totalCount = loadedCount;
      if (newItems.length < _pageSize ||
          (getPlaylistIdFromQueryList(widget.queries) != null &&
              !_playlistCursors.containsKey(loadedCount))) {
        _reachedEnd = true;
      }
    } catch (error) {
      if (!mounted || generation != _generation) return;
      _loadingIndices.remove(cursor);
      _loadFailed(error);
    }
  }

  Future<void> _loadPage(int cursor) async {
    final generation = _generation;
    if (_loadingIndices.contains(cursor) || _reachedEnd) return;

    // Immediately mark as loading to prevent duplicate requests
    _loadingIndices.add(cursor);

    try {
      final newItems = await _fetchPage(cursor);

      if (!mounted || generation != _generation) return;

      SchedulerBinding.instance.addPostFrameCallback((_) {
        if (!mounted || generation != _generation) return;
        setState(() {
          for (var i = 0; i < newItems.length; i++) {
            _loadedItems[cursor + i] = newItems[i];
          }
          _loadingIndices.remove(cursor);

          // Check if we've reached the end. Never inflate _totalCount with a
          // phantom page; pagination is driven by near-end prefetch and scroll
          // extent instead.
          final loadedCount = cursor + newItems.length;
          _totalCount = loadedCount;
          if (newItems.length < _pageSize ||
              (getPlaylistIdFromQueryList(widget.queries) != null &&
                  !_playlistCursors.containsKey(loadedCount))) {
            _reachedEnd = true;
          }
        });
      });
      // Nothing moves on the page while it waits, so the frame that applies
      // what arrived is asked for.
      SchedulerBinding.instance.ensureVisualUpdate();
    } catch (error) {
      if (!mounted || generation != _generation) return;

      // A later playlist page conflicts when the playlist changed after its first
      // page was listed, as when another client edits a Subsonic playlist. The
      // cursors no longer fit, so list the playlist again from its first page,
      // which cannot conflict.
      if (error is RequestFailure &&
          error.kind == RequestErrorKind.conflict &&
          getPlaylistIdFromQueryList(widget.queries) != null) {
        SchedulerBinding.instance.addPostFrameCallback((_) {
          if (!mounted || generation != _generation) return;
          _restartListing();
        });
        SchedulerBinding.instance.ensureVisualUpdate();
        return;
      }

      SchedulerBinding.instance.addPostFrameCallback((_) {
        if (!mounted || generation != _generation) return;
        setState(() {
          _loadingIndices.remove(cursor);
          _failedPages.add(cursor);
        });
        if (!_shownFailure(error)) return;
        // Tracks already loaded stay on the page.
        if (_loadedItems.isNotEmpty) {
          logger.w('Failed to load tracks from $cursor: $error');
        }
        _loadFailed(error);
      });
      SchedulerBinding.instance.ensureVisualUpdate();
    }
  }

  // Failures the page shows instead of its tracks. A request that got no answer in time would
  // otherwise leave the page empty.
  static bool _shownFailure(Object error) =>
      error is RequestFailure || error is TimeoutException;

  void _checkAndLoadItem(int index) {
    if (_reloading) return;
    if (_loadedItems.containsKey(index) ||
        (index >= _totalCount && _reachedEnd)) {
      return;
    }
    final pageStart = (index ~/ _pageSize) * _pageSize;
    if (_loadingIndices.contains(pageStart) ||
        _failedPages.contains(pageStart)) {
      return;
    }

    _loadPage(pageStart);
  }

  /// Requests the next page when the caller's scroll viewport approaches the
  /// end of the currently loaded items.
  void maybeLoadMore() {
    if (_reloading || _reachedEnd || !_isInitialized) return;
    _checkAndLoadItem(_totalCount);
  }

  bool _onScrollNotification(
    ScrollNotification notification,
    Axis expectedAxis,
  ) {
    if (notification.metrics.axis != expectedAxis) return false;
    if (notification is ScrollUpdateNotification ||
        notification is ScrollMetricsNotification) {
      if (!_reloading &&
          !_reachedEnd &&
          _isInitialized &&
          notification.metrics.extentAfter < _scrollPrefetchExtent) {
        _checkAndLoadItem(_totalCount);
      }
    }
    return false;
  }

  // Distance in logical pixels before the end of loaded content at which the
  // next page is requested.
  static const double _scrollPrefetchExtent = 512.0;

  InternalMediaFile? _getItem(int index) {
    _checkAndLoadItem(index);
    // Prefetch at most the single next page immediately after what is loaded,
    // without inflating totalCount with phantom placeholder items.
    if (!_reachedEnd && index + _loadAhead >= _totalCount) {
      _checkAndLoadItem(_totalCount);
    }
    return _loadedItems[index];
  }

  @override
  Widget build(BuildContext context) {
    final failure = _failure == null
        ? null
        : Center(child: Text(requestErrorText(S.of(context), _failure!)));
    if (failure != null && widget.header == null) {
      return widget.asSliver ? SliverToBoxAdapter(child: failure) : failure;
    }
    if (!_isInitialized && widget.header == null) {
      const ring = Center(child: ProgressRing());
      return widget.asSliver ? const SliverToBoxAdapter(child: ring) : ring;
    }

    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.belt,
        DeviceType.dock,
        DeviceType.zune,
        DeviceType.tv,
      ],
      builder: (context, detected) {
        final activeBreakpoint = widget.layout ?? detected;
        // The failure follows the header where the tracks would be, along the
        // list. The header is in the flex from the start, so that it keeps
        // its state when the failure comes.
        final header = widget.header == null
            ? null
            : Flex(
                direction:
                    activeBreakpoint == DeviceType.band ||
                        activeBreakpoint == DeviceType.belt
                    ? Axis.horizontal
                    : Axis.vertical,
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [widget.header!, ?failure],
              );
        if (activeBreakpoint == DeviceType.belt) {
          return NotificationListener<ScrollNotification>(
            onNotification: (n) => _onScrollNotification(n, Axis.horizontal),
            child: BeltContainer(
              child: BandScreenTrackList(
                totalCount: _totalCount,
                getItem: _getItem,
                queries: widget.queries,
                mode: widget.mode,
                reloadData: _restartListing,
                header: header,
              ),
            ),
          );
        }

        if (activeBreakpoint == DeviceType.dock ||
            activeBreakpoint == DeviceType.band) {
          final axis = activeBreakpoint == DeviceType.dock
              ? Axis.vertical
              : Axis.horizontal;
          return NotificationListener<ScrollNotification>(
            onNotification: (n) => _onScrollNotification(n, axis),
            child: BandScreenTrackList(
              totalCount: _totalCount,
              getItem: _getItem,
              queries: widget.queries,
              mode: widget.mode,
              reloadData: _restartListing,
              header: header,
            ),
          );
        }

        if (activeBreakpoint == DeviceType.zune) {
          return NotificationListener<ScrollNotification>(
            onNotification: (n) => _onScrollNotification(n, Axis.vertical),
            child: SmallScreenTrackList(
              totalCount: _totalCount,
              getItem: _getItem,
              queries: widget.queries,
              mode: widget.mode,
              reloadData: _restartListing,
              header: header,
            ),
          );
        }

        if (failure != null) {
          return widget.asSliver ? SliverToBoxAdapter(child: failure) : failure;
        }
        if (widget.asSliver) {
          return LargeScreenTrackListSliver(
            totalCount: _totalCount,
            getItem: _getItem,
            queries: widget.queries,
            mode: widget.mode,
            reloadData: _restartListing,
            underTitle: widget.underTitle,
            viewportHeight: widget.sliverViewportHeight ?? 0,
            availableHeight: widget.sliverAvailableHeight ?? 0,
            topOffset: widget.sliverTopOffset,
            startPadding: widget.sliverStartPadding,
            endPadding: widget.sliverEndPadding,
          );
        }
        return NotificationListener<ScrollNotification>(
          onNotification: (n) => _onScrollNotification(n, Axis.horizontal),
          child: LargeScreenTrackList(
            totalCount: _totalCount,
            getItem: _getItem,
            queries: widget.queries,
            mode: widget.mode,
            reloadData: _restartListing,
            underTitle: widget.underTitle,
          ),
        );
      },
    );
  }

  @override
  void dispose() {
    _animationTimer?.cancel();
    _contentSubscription?.cancel();
    super.dispose();
  }
}
