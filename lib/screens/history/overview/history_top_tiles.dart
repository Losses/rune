part of 'history_overview.dart';

/// A single observer gates the three rolling tiles when the panorama or
/// vertical page scrolls away. No ticker or periodic wake-up is needed.
class _VisibleTiles extends StatefulWidget {
  const _VisibleTiles({required this.child});

  final Widget child;

  @override
  State<_VisibleTiles> createState() => _VisibleTilesState();
}

class _VisibleTilesState extends State<_VisibleTiles> {
  ScrollPosition? _position;
  late Size _viewport;
  bool _active = true;
  bool _scheduled = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _viewport = MediaQuery.sizeOf(context);
    final position = Scrollable.maybeOf(context)?.position;
    if (position != _position) {
      _position?.removeListener(_checkBounds);
      _position = position?..addListener(_checkBounds);
    }
    _checkBounds();
  }

  void _checkBounds() {
    if (_scheduled) return;
    _scheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scheduled = false;
      if (!mounted) return;
      final rect = HistoryStageLayoutScope.paneBounds(context);
      final window = Offset.zero & _viewport;
      final viewport =
          HistoryStageLayoutScope.viewportBounds(context)?.intersect(window) ??
          window;
      final visible =
          rect == null || (!viewport.isEmpty && rect.overlaps(viewport));
      if (_active != visible) setState(() => _active = visible);
    });
  }

  @override
  void dispose() {
    _position?.removeListener(_checkBounds);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      TickerMode(enabled: _active, child: widget.child);
}

/// Three units across by three down, as on Start. A short pane or large
/// type switches to a single sleeve and naturally sized rows.
class _TopTiles extends StatelessWidget {
  const _TopTiles({
    required this.core,
    required this.side,
    required this.scope,
  });
  final HistoryPeriodScope scope;
  final HistoryOverviewCoreResponse core;
  final double side;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final artist = core.topArtists.firstOrNull;
    final album = core.topAlbums.firstOrNull;
    final track = core.topTracks.firstOrNull;
    final artistUnit = core.uniqueArtists == 1
        ? s.historyArtist
        : s.historyArtists;
    final albumUnit = core.uniqueAlbums == 1 ? s.historyAlbum : s.historyAlbums;
    final lead = [
      if (artist != null)
        RankedHistoryEntity(
          kind: HistoryEntityKindSignal.artist,
          key: artist.artistKey,
          name: artist.name,
          plays: artist.plays,
          listenedMs: artist.listenedMs,
          rank: artist.rank,
        ),
      if (album != null)
        RankedHistoryEntity(
          kind: HistoryEntityKindSignal.album,
          key: album.albumKey,
          name: album.title,
          artist: album.artist,
          plays: album.plays,
          listenedMs: album.listenedMs,
          rank: album.rank,
          coverArtUuid: album.coverArtUuid,
        ),
      if (track != null)
        RankedHistoryEntity(
          kind: HistoryEntityKindSignal.track,
          key: track.trackKey,
          name: track.title,
          artist: track.artist,
          album: track.album,
          plays: track.plays,
          listenedMs: track.listenedMs,
          rank: track.rank,
          coverArtUuid: track.coverArtUuid,
        ),
    ];
    String title(RankedHistoryEntity item) => switch (item.kind) {
      HistoryEntityKindSignal.artist => s.historyTopArtist,
      HistoryEntityKindSignal.album => s.historyTopAlbum,
      HistoryEntityKindSignal.track => s.historyTopTrack,
    };
    if (lead.isEmpty) return const HistoryRawStateBanner(isEmpty: true);
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    if (side < 295 * scale || lead.length < 3) {
      return HistoryRawPane(
        spacing: 12,
        children: [
          AspectRatio(
            aspectRatio: 1,
            child: HistoryAction(
              label: '${title(lead.first)}, ${lead.first.label(context)}',
              reveal: true,
              onPressed: () => lead.first.open(context),
              child: _ArtistFace(lead.first, title(lead.first)),
            ),
          ),
          for (final item in lead.skip(1))
            DetailEntry(
              entityKey: item.key,
              kind: item.kind,
              title: item.name,
              artist: item.artist ?? '',
              detail: title(item),
              value: s.historyPlaysCount(item.plays),
              coverArtUuid: item.coverArtUuid,
              showArtwork: true,
            ),
          DetailGrid(
            minWidth: 85,
            children: [
              HistoryFigure(
                value: '${core.uniqueArtists}',
                label: artistUnit,
                size: 30,
              ),
              HistoryFigure(
                value: '${core.uniqueAlbums}',
                label: albumUnit,
                size: 30,
              ),
            ],
          ),
        ],
      );
    }
    final m = HistoryMetro.of(context);
    final gap = side < 350 ? 6.0 : 10.0;
    final unit = (side - 2 * gap) / 3;
    final two = 2 * unit + gap;
    final count = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    final top = lead.first;
    final runner = lead[1];
    final song = lead.last;
    final prior = core.spread.prevNewArtistPlaysPct;
    final newShare = core.spread.newArtistPlaysPct;
    final earlier = parseCalendarDateUtc(
      core.resolvedRange.previous?.startDate,
    );
    final locale = verifiedHistoryDateLocale(context);
    final previous = earlier == null
        ? null
        : switch (scope) {
            HistoryPeriodScopeYear() => DateFormat.y(locale).format(earlier),
            HistoryPeriodScopeMonth() => DateFormat.yMMMM(
              locale,
            ).format(earlier),
            _ => s.historyPreviousPeriod,
          };
    final leaders = core.topTracks.take(5);
    final leaderCount = leaders.length;
    final leaderShare = _sharePercent(
      leaders.fold<int>(0, (sum, entry) => sum + entry.plays),
      core.plays,
    );
    final change = artist?.rankDelta;
    final share = _sharePercent(top.plays, core.plays);
    final newLine = newShare == null
        ? '${core.spread.newArtists} / ${core.uniqueArtists}'
        : previous != null && prior != null
        ? s.historyTilePrevious('${prior.round()}%', previous)
        : s.historyOfTotalPlays;
    final newValue = '${(newShare ?? core.spread.newArtistsPct).round()}%';
    final albums =
        '${count.format(core.uniqueAlbums)} $albumUnit';
    final artists = count.format(core.uniqueArtists);

    Widget tile(
      int index,
      double width,
      double height, {
      required Widget front,
      required String label,
      required VoidCallback activate,
      Widget? back,
      int delay = 0,
      Color? color,
    }) => SizedBox(
      width: width,
      height: height,
      child: HistoryEntrance(
        index: index,
        horizontal: true,
        child: _RollingTile(
          label: label,
          activate: activate,
          color: color ?? m.tile,
          delay: delay,
          front: front,
          back: back,
        ),
      ),
    );

    void openArtists() =>
        $push(historyTopChartsRoute, arguments: HistoryEntityKindSignal.artist);
    return SizedBox.square(
      dimension: side,
      child: Column(
        spacing: gap,
        children: [
          Row(
            spacing: gap,
            children: [
              tile(
                0,
                two,
                two,
                label: [
                  s.historyTopArtist,
                  top.label(context, roundedTime: true),
                  if (share != null) s.historyTileArtistShare(share),
                ].join(', '),
                activate: () => top.open(context),
                front: _ArtistFace(top, s.historyTopArtist),
                back: _TileText(
                  fill: m.reverseFill,
                  label: s.historyTopArtist,
                  value: count.format(top.plays),
                  lines: [
                    '${s.historyPlayUnit(top.plays)}, ${historyHours(context, top.listenedMs)}',
                    if (share != null) s.historyTileArtistShare(share),
                    if (previous != null)
                      if (change == null)
                        s.historyNewBadge
                      else if (change == 0)
                        s.historyTileAlsoFirst(previous)
                      else
                        s.historyTilePriorRank('${1 + change}', previous),
                  ],
                ),
              ),
              Column(
                spacing: gap,
                children: [
                  tile(
                    1,
                    unit,
                    unit,
                    delay: 2500,
                    label: '${s.historyTopAlbum}, ${runner.label(context)}',
                    activate: () => runner.open(context),
                    front: _art(runner),
                    back: _TileText(
                      fill: m.reverseFill,
                      label: s.historyTopAlbum,
                      name: runner.name,
                      lines: [?runner.artist],
                    ),
                  ),
                  tile(
                    2,
                    unit,
                    unit,
                    color: m.accentFill,
                    label:
                        '${s.historyNewArtists}, $newValue, $newLine. ${s.historyOpenTopCharts}',
                    activate: openArtists,
                    front: _TileText(
                      label: s.historyNewArtists,
                      value: newValue,
                      lines: [newLine],
                      fill: m.accentFill,
                    ),
                  ),
                ],
              ),
            ],
          ),
          Row(
            spacing: gap,
            children: [
              tile(
                3,
                two,
                unit,
                delay: 5000,
                label: [
                  s.historyTopTrack,
                  song.label(context),
                  if (leaderShare != null)
                    s.historyTracksLegend(leaderShare, leaderCount),
                ].join(', '),
                activate: () => song.open(context),
                front: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _art(song, unit),
                    Expanded(
                      child: _TileText(
                        label: s.historyTopTrack,
                        name: song.name,
                        lines: [
                          [
                            ?song.artist,
                            s.historyPlaysCount(song.plays),
                          ].join(', '),
                        ],
                      ),
                    ),
                  ],
                ),
                back: leaderShare == null
                    ? null
                    : _TileText(
                        fill: m.reverseFill,
                        label: s.historyTileTopTracks(leaderCount),
                        value: leaderShare,
                        lines: [
                          leaderCount == 5
                              ? s.historyTileFiveNote
                              : s.historyTileTopTracksNote(leaderCount),
                        ],
                      ),
              ),
              tile(
                4,
                unit,
                unit,
                label:
                    '$artistUnit, $artists, $albums. ${s.historyOpenTopCharts}',
                activate: openArtists,
                front: _TileText(
                  label: artistUnit,
                  value: artists,
                  lines: [albums],
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

Widget _art(RankedHistoryEntity item, [double? size]) => HistoryArtwork(
  title: item.name,
  artist: item.artist,
  album: item.album,
  size: size,
  coverArtUuid: item.coverArtUuid,
  entityKey: item.key,
  kind: item.kind,
);

class _ArtistFace extends StatelessWidget {
  const _ArtistFace(this.item, this.caption);
  final RankedHistoryEntity item;
  final String caption;
  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    return Stack(
      fit: StackFit.expand,
      children: [
        _art(item),
        Align(
          alignment: Alignment.bottomCenter,
          child: Container(
            width: double.infinity,
            color: m.artworkCaption,
            padding: const EdgeInsets.all(10),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  caption.toUpperCase(),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: m.type(
                    12,
                    weight: FontWeight.w600,
                    height: 1.2,
                    tracking: .08,
                    color: m.secondary,
                  ),
                ),
                Text(
                  item.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: m.type(
                    20,
                    weight: FontWeight.w300,
                    height: 1.15,
                    color: m.ink,
                  ),
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

class _TileText extends StatelessWidget {
  const _TileText({
    required this.label,
    this.value,
    this.name,
    this.lines = const [],
    this.fill,
  });
  final String label;
  final String? value, name;
  final List<String> lines;
  final Color? fill;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final foreground = fill == null ? m.ink : historyOnColor(fill!);
    final tint = fill == null ? m.secondary : foreground;
    return LayoutBuilder(
      builder: (context, box) {
        final inset = box.maxWidth < 120 ? 6.0 : 10.0;
        return Padding(
          padding: EdgeInsets.all(inset),
          child: FittedBox(
            fit: BoxFit.scaleDown,
            alignment: AlignmentDirectional.bottomStart,
            child: SizedBox(
              width: box.maxWidth - 2 * inset,
              child: Column(
                spacing: 2,
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    label.toUpperCase(),
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: m.type(
                      12,
                      color: tint,
                      weight: FontWeight.w600,
                      height: 1.2,
                      tracking: .08,
                    ),
                  ),
                  if (name case final text?)
                    Text(
                      text,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: m.type(15, height: 1.15, color: foreground),
                    ),
                  if (value case final text?)
                    FittedBox(
                      fit: BoxFit.scaleDown,
                      child: Text(
                        text,
                        maxLines: 1,
                        style: m.type(
                          42,
                          weight: FontWeight.w200,
                          height: 1,
                          color: foreground,
                          tabular: true,
                        ),
                      ),
                    ),
                  for (final line in lines)
                    Text(
                      line,
                      maxLines: fill == null ? 1 : 2,
                      overflow: TextOverflow.ellipsis,
                      style: m.type(
                        12,
                        height: fill == null ? 1.2 : 1.3,
                        color: tint,
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

/// Monotonic stopwatch factory for rolling tile holds; tests may override this
/// to advance elapsed hold time deterministically without wall-clock drift.
@visibleForTesting
Stopwatch Function() debugHistoryTileStopwatchFactory = Stopwatch.new;

/// The two transitions last 600 ms each. The two stationary faces use
/// one-shot timers so the panorama does not run a ticker while nothing moves.
class _RollingTile extends StatefulWidget {
  const _RollingTile({
    required this.front,
    required this.back,
    required this.delay,
    required this.color,
    required this.label,
    required this.activate,
  });

  final Widget front;
  final Widget? back;
  final int delay;
  final Color color;
  final String label;
  final VoidCallback activate;

  @override
  State<_RollingTile> createState() => _RollingTileState();
}

class _RollingTileState extends State<_RollingTile>
    with SingleTickerProviderStateMixin {
  late final AnimationController _roll = AnimationController(vsync: this);
  Timer? _timer;
  late final Stopwatch _hold = debugHistoryTileStopwatchFactory();
  Duration? _remaining;
  bool _hover = false;
  bool _focus = false;
  bool _disabled = false;
  bool _visible = false;
  bool _towardBack = true;
  bool _started = false;
  bool _down = false;
  bool get _paused =>
      widget.back == null || _disabled || !_visible || _hover || _focus;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _disabled =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    _visible =
        TickerMode.valuesOf(context).enabled &&
        (ModalRoute.isCurrentOf(context) ?? true);
    _sync();
  }

  @override
  void didUpdateWidget(_RollingTile oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.label != widget.label ||
        (oldWidget.back == null) != (widget.back == null)) {
      _reset();
      _sync();
    }
  }

  void _reset() {
    _timer?.cancel();
    _timer = null;
    _hold
      ..stop()
      ..reset();
    _remaining = null;
    _roll.reset();
    _towardBack = true;
    _started = false;
  }

  void _sync() {
    if (_disabled) {
      _reset();
    } else if (_paused) {
      if (_timer != null) {
        _timer!.cancel();
        _timer = null;
        _hold.stop();
        final remaining = _remaining ?? Duration.zero;
        _remaining = _hold.elapsed >= remaining
            ? Duration.zero
            : remaining - _hold.elapsed;
      }
      _roll.stop();
    } else if (!_roll.isAnimating && _timer == null) {
      if (_roll.value > 0 && _roll.value < 1) {
        _flip();
      } else {
        final hold = !_started
            ? 7000 + widget.delay
            : _towardBack
            ? 4800
            : 4000;
        final delay = _remaining ?? Duration(milliseconds: hold);
        _remaining = delay;
        _hold
          ..reset()
          ..start();
        _timer = Timer(delay, _flip);
      }
    }
  }

  void _flip() {
    _timer = null;
    _hold.stop();
    _remaining = null;
    if (_paused) return;
    _started = true;
    final target = _towardBack ? 1.0 : 0.0;
    _roll
        .animateTo(
          target,
          duration: Duration(
            milliseconds: (600 * (_roll.value - target).abs()).round(),
          ),
          curve: HistoryMetro.ease,
        )
        .whenComplete(() {
          if (!mounted || _roll.value != target) return;
          _towardBack = !_towardBack;
          _sync();
        });
  }

  @override
  void dispose() {
    _timer?.cancel();
    _roll.dispose();
    super.dispose();
  }

  void _press(bool down) {
    if (!_disabled && down != _down) setState(() => _down = down);
  }

  @override
  Widget build(BuildContext context) {
    final back = widget.back;
    return Listener(
      onPointerDown: (_) => _press(true),
      onPointerUp: (_) => _press(false),
      onPointerCancel: (_) => _press(false),
      child: AnimatedScale(
        scale: _down && !_disabled ? .97 : 1,
        duration: _disabled ? Duration.zero : const Duration(milliseconds: 160),
        curve: HistoryMetro.ease,
        child: HistoryAction(
          label: widget.label,
          tooltip: widget.label,
          onPressed: widget.activate,
          showHoverDecoration: false,
          reveal: true,
          pressure: false,
          onHover: (v) {
            _hover = v;
            _sync();
          },
          onFocusChange: (v) {
            _focus = v;
            _sync();
          },
          child: ColoredBox(
            color: widget.color,
            child: back == null || _disabled
                ? widget.front
                : ClipRect(
                    child: Stack(
                      fit: StackFit.expand,
                      children: [
                        SlideTransition(
                          position: Tween(
                            begin: Offset.zero,
                            end: const Offset(0, -1),
                          ).animate(_roll),
                          child: RepaintBoundary(child: widget.front),
                        ),
                        SlideTransition(
                          position: Tween(
                            begin: const Offset(0, 1),
                            end: Offset.zero,
                          ).animate(_roll),
                          child: ColoredBox(
                            color: HistoryMetro.of(context).reverseFill,
                            child: back,
                          ),
                        ),
                      ],
                    ),
                  ),
          ),
        ),
      ),
    );
  }
}
