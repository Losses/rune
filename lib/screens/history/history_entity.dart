import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:intl/intl.dart' show NumberFormat;
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/router_path.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/api/history/history_artwork.dart';
import '../../utils/api/operate_playback_with_mix_query.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/dialogs/information/error.dart';
import '../../utils/dialogs/information/information.dart';
import '../../utils/l10n.dart';
import '../../utils/playing_item.dart';
import '../../utils/query_list.dart';
import '../../utils/router/navigation.dart';
import 'collection/history_artwork.dart';
import 'collection/history_entity_statistics.dart';
import 'details/history_detail_widgets.dart';
import 'history_route_parameters.dart';
import 'widgets/history_charts.dart';
import 'widgets/history_metro.dart';
import 'widgets/history_raw_widgets.dart';
import 'widgets/history_scoped_loader.dart';
import 'widgets/history_tiles.dart';

part 'collection/history_entity_content.dart';

/// Fetches the entity for the visible scope. The local day anchors rolling
/// periods to the same date as the source chart.
typedef HistoryEntityQuery =
    Future<HistoryEntityFlyoutResponse> Function(
      HistoryEntityRefSignal entity,
      HistoryPeriodScope scope, {
      String? todayLocalDate,
    });

/// The content of the History artist, album or track flyout.
///
/// A single dialog owns the entire drill-down stack, so its scrim, player and
/// return focus survive transitions between related items.
class HistoryEntityPage extends StatefulWidget {
  const HistoryEntityPage({
    super.key,
    this.parameter,
    this.compact = false,
    this.onClose,
    this.onLocate,
    this.onCalendar,
  });

  /// Omitted when the page was opened through Rune's page navigator.
  final HistoryEntityParameter? parameter;
  final bool compact;
  final VoidCallback? onClose;

  /// Allows the caller to dismiss the dialog before centering Cosmos.
  final ValueChanged<String>? onLocate;

  /// Receives a recorded local calendar day, in YYYY-MM-DD form.
  final ValueChanged<String>? onCalendar;

  @override
  State<HistoryEntityPage> createState() => _HistoryEntityPageState();
}

enum _Motion { enter, push, pop }

// Retain only lightweight navigation state for distant ancestors. Two recent
// reports make a track → album → artist round-trip instant on a large library.
class _Visit {
  _Visit(this.parameter);
  final HistoryEntityParameter parameter;
  double offset = 0;
  HistoryEntityRefSignal? source;
  ({
    HistoryEntityFlyoutResponse report,
    HistoryPeriodScope scope,
    int library,
    int revision,
    String day,
  })?
  saved;
}

class _HistoryEntityPageState extends State<HistoryEntityPage>
    with
        HistoryScopedLoaderMixin<
          HistoryEntityPage,
          HistoryEntityFlyoutResponse
        > {
  final _stack = <_Visit>[];
  final _scroll = ScrollController(keepScrollOffset: false);
  final _backFocus = FocusNode(debugLabel: 'History flyout back');
  final _sourceFocus = FocusNode(debugLabel: 'History flyout source');
  _Visit? get _current => _stack.lastOrNull;
  bool get _nested => _stack.length > 1;
  final _loadedMeta = Expando<({int revision, String day})>();
  ({int revision, String day})? _committed;
  bool _initialized = false;
  bool _startingPlayback = false;
  _Motion _motion = _Motion.enter;

  @override
  bool get canLoadHistoryData =>
      _current?.parameter.key.trim().isNotEmpty == true;

  @override
  RequestCapability selectCapability(RequestCapabilities capabilities) =>
      capabilities.historyEntityFlyoutRequest;

  @override
  void didChangeDependencies() {
    if (!_initialized) {
      _initialized = true;
      final parameter =
          widget.parameter ??
          extractHistoryRouteParameter<HistoryEntityParameter>(
            ModalRoute.of(context)?.settings.arguments ?? $router.parameter,
          );
      if (parameter != null) _stack.add(_Visit(parameter));
    }
    super.didChangeDependencies();
  }

  @override
  void didUpdateWidget(HistoryEntityPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    final next = widget.parameter;
    if (next == null ||
        (next.kind == oldWidget.parameter?.kind &&
            next.key == oldWidget.parameter?.key)) {
      return;
    }
    _stack
      ..clear()
      ..add(_Visit(next));
    _motion = _Motion.enter;
    reloadHistoryData(notify: false);
  }

  @override
  void dispose() {
    _scroll.dispose();
    _backFocus.dispose();
    _sourceFocus.dispose();
    super.dispose();
  }

  @override
  Future<HistoryEntityFlyoutResponse> loadHistoryData(
    HistoryPeriodScope scope,
  ) async {
    final visit = _current!;
    final param = visit.parameter;
    final provider = context.read<HistoryScopeProvider>();
    final saved = visit.saved;
    visit.saved = null;
    if (saved != null &&
        saved.scope == scope &&
        saved.library == provider.libraryGeneration &&
        saved.revision == provider.historyRevision &&
        saved.day == provider.todayLocalDate) {
      _loadedMeta[saved.report] = (revision: saved.revision, day: saved.day);
      return saved.report;
    }
    final revision = provider.historyRevision;
    final day = provider.todayLocalDate;
    final query =
        context.read<HistoryEntityQuery?>() ?? fetchHistoryEntityFlyout;
    final result = await query(
      HistoryEntityRefSignal(kind: param.kind, key: param.key),
      scope,
      todayLocalDate: day,
    );
    _loadedMeta[result] = (revision: revision, day: day);
    return result;
  }

  void _open(HistoryEntityKindSignal kind, HistoryRelatedEntityItem item) {
    final provider = context.read<HistoryScopeProvider>();
    final visit = _current!;
    final committed = _committed;
    if (_stack.length >= 3) _stack[_stack.length - 3].saved = null;
    if (data != null &&
        !isLoading &&
        loadError == null &&
        committed != null &&
        committed.revision == provider.historyRevision &&
        committed.day == provider.todayLocalDate) {
      visit.saved = (
        report: data!,
        scope: activeScope!,
        library: activeLibraryGeneration!,
        revision: committed.revision,
        day: committed.day,
      );
    }
    visit
      ..offset = _scroll.hasClients ? _scroll.offset : 0
      ..source = HistoryEntityRefSignal(kind: kind, key: item.key);
    _stack.add(
      _Visit(
        HistoryEntityParameter(
          kind: kind,
          key: item.key,
          displayName: item.name,
        ),
      ),
    );
    _switchTo(_Motion.push);
  }

  void _back() {
    if (!_nested) {
      if (widget.onClose != null) {
        widget.onClose!();
      } else {
        $pop();
      }
      return;
    }
    _stack.removeLast();
    _switchTo(_Motion.pop);
  }

  void _switchTo(_Motion direction) {
    setState(() => _motion = direction);
    _backFocus.requestFocus();
    reloadHistoryData(notify: false);
  }

  @override
  void onDataLoaded(HistoryEntityFlyoutResponse report) {
    _committed = _loadedMeta[report];
    final visit = _current;
    if (_motion != _Motion.pop || visit?.source == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || visit != _current || !_scroll.hasClients) return;
      final position = _scroll.position;
      _scroll.jumpTo(visit!.offset.clamp(0.0, position.maxScrollExtent));
      if (_sourceFocus.context != null) _sourceFocus.requestFocus();
      visit.source = null;
    });
  }

  void _locate(String key) {
    if (widget.onLocate != null) {
      widget.onLocate!(key);
      return;
    }
    $push(
      historyCosmosRoute,
      arguments: HistoryCosmosParameter(focusTrackKey: key),
    );
  }

  void _calendar(String date) {
    if (widget.onCalendar != null) {
      widget.onCalendar!(date);
      return;
    }
    $push(
      historyCalendarRoute,
      arguments: HistoryCalendarParameter(selectedDate: date),
    );
  }

  Future<void> _play(String key) async {
    if (_startingPlayback) return;
    final visit = _current;
    final provider = context.read<HistoryScopeProvider>();
    final generation = provider.libraryGeneration;
    final scope = provider.scope;
    bool current() =>
        _current == visit &&
        generation == provider.libraryGeneration &&
        scope == provider.scope &&
        ModalRoute.of(context)?.isCurrent != false;
    setState(() => _startingPlayback = true);
    try {
      final items = await fetchHistoryArtwork([
        HistoryEntityRefSignal(kind: HistoryEntityKindSignal.track, key: key),
      ], bakeCovers: false);
      if (!mounted || !current()) return;
      final fileId = items.firstOrNull?.fileId;
      if (fileId == null) {
        await showInformationDialog(
          context: context,
          title: S.of(context).play,
          subtitle: S.of(context).historyPlayUnavailable,
        );
        return;
      }
      await operatePlaybackWithMixQuery(
        queries: const QueryList([]),
        source: HistoryPlaySourceContext.queue,
        playbackMode: null,
        hintPosition: 0,
        initialPlaybackId: fileId,
        instantlyPlay: true,
        operateMode: PlaylistOperateMode.replace,
        fallbackPlayingItems: [PlayingItem.inLibrary(fileId)],
      );
    } catch (error) {
      if (!mounted || !current()) return;
      final s = S.of(context);
      await showErrorDialog(
        context: context,
        title: s.play,
        errorMessage: error is RequestFailure
            ? requestFailureMessage(s, error)
            : s.unknownError,
        technicalDetails: error is RequestFailure ? null : error.toString(),
      );
    } finally {
      if (mounted) setState(() => _startingPlayback = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return PopScope<Object?>(
      canPop: !_nested,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop && _nested) _back();
      },
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(
            LogicalKeyboardKey.escape,
            includeRepeats: false,
          ): _back,
          const SingleActivator(LogicalKeyboardKey.home): () => _page(0),
          const SingleActivator(LogicalKeyboardKey.end): () => _page(1),
          const SingleActivator(LogicalKeyboardKey.pageDown): () => _page(.85),
          const SingleActivator(LogicalKeyboardKey.pageUp): () => _page(-.85),
        },
        child: Focus(
          // Receive Escape from the first frame, without drawing a focus
          // ring around the close button until the user tabs to it.
          autofocus: widget.onClose != null,
          skipTraversal: true,
          includeSemantics: false,
          child: FocusTraversalGroup(
            // The identity links can mount after the charts. Preserve the
            // visible reading order independently of widget creation order.
            policy: OrderedTraversalPolicy(
              secondary: WidgetOrderTraversalPolicy(),
            ),
            child: Align(
              alignment: Alignment.topRight,
              child: ConstrainedBox(
                constraints: BoxConstraints(
                  maxWidth: widget.compact ? 460 : 560,
                ),
                child: ClipRect(child: LayoutBuilder(builder: _layout)),
              ),
            ),
          ),
        ),
      ),
    );
  }

  void _page(double fraction) {
    if (_scroll.positions.length != 1) return;
    final p = _scroll.position;
    final target = switch (fraction) {
      0 => p.minScrollExtent,
      1 => p.maxScrollExtent,
      _ => (p.pixels + p.viewportDimension * fraction).clamp(
        p.minScrollExtent,
        p.maxScrollExtent,
      ),
    };
    if (MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      _scroll.jumpTo(target);
    } else {
      _scroll.animateTo(
        target,
        duration: const Duration(milliseconds: 220),
        curve: HistoryMetro.ease,
      );
    }
  }

  Widget _layout(BuildContext context, BoxConstraints bounds) {
    final s = S.of(context);
    final parameter = _current?.parameter;
    final report = data;
    final kind = parameter?.kind;
    final title = switch (kind) {
      HistoryEntityKindSignal.album => s.historyAlbum,
      HistoryEntityKindSignal.artist => s.historyArtist,
      HistoryEntityKindSignal.track => s.historyTrack,
      null => s.historyEntity,
    };
    final name =
        report != null &&
            report.displayName.isNotEmpty &&
            report.displayName != parameter?.key
        ? report.displayName
        : parameter?.displayName ?? s.historyEntity;
    final color = historyWorldColor(
      context,
      report?.soundWorld ?? '',
      role: HistoryWorldRole.filledSurface,
    );

    final width = bounds.maxWidth;
    final scale = MediaQuery.textScalerOf(context).scale(16) / 16;
    final short = bounds.maxHeight < 200;
    final compact = widget.compact || width < 500 || short;
    final edge = width < 200
        ? 6.0
        : width < 360
        ? 14.0
        : width < 445
        ? 20.0
        : 32.0;
    // At Band heights the heading scrolls with the content.
    final fixed = bounds.maxHeight >= 260 * scale && width >= 220 * scale;
    final header = FocusTraversalOrder(
      order: const NumericFocusOrder(0),
      child: _EntityHeader(
        name: name,
        title: title,
        motion: _motion,
        visit: _current,
        color: color,
        edge: edge,
        compact: compact,
        short: short,
        focus: _backFocus,
        label: _nested ? s.back : s.close,
        onBack: _back,
      ),
    );
    final sections = parameter == null || report == null
        ? <Widget>[
            HistoryRawStateBanner(
              isUnavailable: !isRequestAvailable,
              isLoading: isLoading,
              isEmpty: true,
              error: loadError,
              onRetry: retryHistoryLoad,
            ),
          ]
        : <Widget>[
            if (loadError != null)
              HistoryRawStateBanner(
                error: loadError,
                isLoading: isLoading,
                onRetry: () => retryHistoryLoad(retainData: true),
              ),
            ..._sections(context, parameter, name, report, color, short),
          ];
    final showReport = report != null;
    Widget body = Padding(
      key: ValueKey(showReport),
      padding: EdgeInsets.fromLTRB(edge, short ? 12 : 24, edge, 48),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final (index, section) in sections.indexed)
            FocusTraversalOrder(
              order: NumericFocusOrder(index + 1.0),
              child: _motion == _Motion.enter && showReport
                  ? _MoveIn(motion: _motion, index: index, child: section)
                  : section,
            ),
        ],
      ),
    );
    if (showReport && _motion != _Motion.enter) {
      body = _MoveIn(motion: _motion, child: body);
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (fixed) header,
        Expanded(
          child: SingleChildScrollView(
            key: ValueKey((_current, activeScope, activeLibraryGeneration)),
            controller: _scroll,
            primary: false,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [if (!fixed) header, body],
            ),
          ),
        ),
      ],
    );
  }

  List<Widget> _sections(
    BuildContext context,
    HistoryEntityParameter parameter,
    String name,
    HistoryEntityFlyoutResponse report,
    Color color,
    bool short,
  ) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final isTrack = parameter.kind == HistoryEntityKindSignal.track;
    final isArtist = parameter.kind == HistoryEntityKindSignal.artist;
    final target = report.topTracks.firstOrNull;
    final trackKey = isTrack ? parameter.key : target?.key;
    final scope = activeScope!;
    final note = parameter.contextNote?.trim();
    final links = _Links(
      open: _open,
      source: _current?.source,
      sourceFocus: _sourceFocus,
    );
    return [
      _Identity(
        name: name,
        parameter: parameter,
        report: report,
        color: color,
        links: links,
        short: short,
        actions: trackKey == null || trackKey.isEmpty
            ? null
            : _Actions(
                track: isTrack ? name : target?.name ?? s.unknownTrack,
                busy: _startingPlayback,
                onPlay: trackKey.contains(':') ? null : () => _play(trackKey),
                onLocate: () => _locate(trackKey),
              ),
      ),
      if (note != null &&
          note.isNotEmpty &&
          !report.artists.any((artist) => artist.name == note) &&
          !report.albums.any((album) => album.name == note))
        Padding(
          padding: const EdgeInsets.only(top: 18),
          child: Text(
            note,
            style: m.type(14, height: 1.45, color: m.secondary),
          ),
        ),
      if (report.plays == 0)
        const HistoryRawStateBanner(isEmpty: true)
      else ...[
        HistoryEntityFigures(
          report: report,
          scope: scope,
          rank:
              report.rank ??
              (scope == parameter.rankScope ? parameter.rank : null),
        ),
        if (report.playStrip.isNotEmpty ||
            report.dailyPlays?.isNotEmpty == true)
          HistoryEntityTrends(
            report: report,
            scope: scope,
            onCalendar: _calendar,
          ),
        if (report.hourlyPlays.isNotEmpty) HistoryEntityHours(report: report),
        if (isTrack)
          HistoryEntityOutcomes(report: report, color: color)
        else ...[
          if (isArtist && report.albums.length > 1)
            _Albums(items: report.albums, links: links),
          if (report.topTracks.isNotEmpty)
            _Tracks(report: report, color: color, links: links),
        ],
        HistoryEntityPlayStrip(report: report, onCalendar: _calendar),
      ],
    ];
  }
}
