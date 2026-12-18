part of 'history_overview.dart';

/// One tap target per report on a strip display. A narrow upright dock keeps
/// the vertical scroll direction and turns the *contents* of long tiles.
List<Widget> _compactPanes(BuildContext context, HistoryOverview view) {
  final s = S.of(context);
  final core = view.core;
  final data = view.breakdown;
  final artists = core.topArtists;
  final top = artists.firstOrNull;
  final track = core.topTracks.firstOrNull;
  final world = data?.soundWorldShares.firstOrNull;
  final spreadAvailable = artists.isNotEmpty && core.spread.artistCredits > 0;
  final spreadFive = artists.take(5).fold<int>(0, (n, t) => n + t.plays);
  final spreadTwenty = artists.take(20).fold<int>(0, (n, t) => n + t.plays);
  final spreadTotal = math.max(core.spread.artistCredits, spreadTwenty);
  final spreadTopShare = spreadAvailable ? 100 * spreadFive / spreadTotal : null;
  final spreadNewShare = core.spread.newArtistPlaysPct;
  final theme = FluentTheme.of(context);
  final width = HistoryStageLayoutScope.of(context).paneWidth;
  final turn = width < 140 && MediaQuery.sizeOf(context).height > 300;
  final compact = width < 130 && !turn;

  Widget tile(
    String title,
    String value,
    IconData icon,
    VoidCallback open, {
    String? detail,
    bool accent = false,
    bool metric = false,
    String? spokenValue,
  }) {
    final foreground = accent
        ? historyOnColor(theme.accentColor)
        : theme.resources.textFillColorPrimary;
    final secondary = accent
        ? foreground
        : theme.resources.textFillColorSecondary;
    final surface = accent
        ? theme.accentColor
        : theme.resources.subtleFillColorSecondary;
    final viewport = MediaQuery.sizeOf(context).height;
    // The iOS accessibility viewport can be as narrow as a Band, with
    // vertical room for names. Give them both lines and the whole row.
    final wrapName = !metric && !turn && width < 158 && viewport > 240;
    final size = turn
        ? math.min(94, width).toDouble()
        : (viewport - 48).clamp(52.0, 86.0);
    final figure = Text(
      value,
      maxLines: wrapName ? 2 : 1,
      overflow: TextOverflow.ellipsis,
      style: theme.typography.titleLarge?.copyWith(
        fontSize: compact || wrapName ? 22 : 30,
        fontWeight: FontWeight.w300,
        color: foreground,
        height: 1.12,
      ),
    );
    // Keep a complete measurement on screen, including units and minutes.
    // A long artist or track name can use the tooltip and spoken label.
    final text = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          title,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: theme.typography.caption?.copyWith(color: secondary),
        ),
        if (metric)
          FittedBox(
            alignment: AlignmentDirectional.centerStart,
            fit: BoxFit.scaleDown,
            child: figure,
          )
        else
          figure,
        if (detail != null)
          Text(
            detail,
            maxLines: wrapName ? 2 : 1,
            overflow: TextOverflow.ellipsis,
            style: theme.typography.caption?.copyWith(color: secondary),
          ),
      ],
    );
    final row = Container(
      constraints: BoxConstraints(minHeight: size),
      width: turn ? 250 : width,
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
      child: Row(
        children: [
          if (!compact && !wrapName) ...[
            Icon(
              icon,
              size: 25,
              color: accent ? foreground : historyAccent(context),
            ),
            const SizedBox(width: 10),
          ],
          Expanded(
            child: turn
                ? LayoutBuilder(
                    builder: (context, bounds) => FittedBox(
                      alignment: AlignmentDirectional.centerStart,
                      fit: BoxFit.scaleDown,
                      child: SizedBox(width: bounds.maxWidth, child: text),
                    ),
                  )
                : text,
          ),
        ],
      ),
    );
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: HistoryAction(
        label: [
          title,
          spokenValue ?? [value, ?detail].join(', '),
        ].join(', '),
        onPressed: open,
        tooltip: [value, ?detail].join(' · '),
        header: true,
        child: ColoredBox(
          color: surface,
          child: turn ? RotatedBox(quarterTurns: 3, child: row) : row,
        ),
      ),
    );
  }

  return [
    tile(
      s.historyListening,
      historyHours(context, core.listenedMs, compact: true),
      Symbols.headphones,
      () => $push(historyActivityRoute),
      detail: s.historyPlaysCount(core.plays),
      spokenValue:
          '${historySpokenHours(context, core.listenedMs)}, ${s.historyPlaysCount(core.plays)}',
      accent: true,
      metric: true,
    ),
    tile(
      s.historyTopCharts,
      top?.name ?? s.historyArtists,
      Symbols.bar_chart,
      () => view._charts(HistoryEntityKindSignal.artist),
      detail: top == null ? null : s.historyPlaysCount(top.plays),
    ),
    if (track != null)
      tile(
        s.historyTopTracks,
        track.title,
        Symbols.music_note,
        () => view._charts(HistoryEntityKindSignal.track),
        detail: track.artist,
      ),
    if (spreadTopShare != null)
      tile(
        s.historySpread,
        detailPercent(spreadTopShare),
        Symbols.donut_small,
        () => view._charts(HistoryEntityKindSignal.artist),
        metric: true,
        detail: spreadNewShare == null
            ? s.historySpreadLabel
            : '${s.historyNewBadge.toLowerCase()} ${detailPercent(spreadNewShare)} · ${s.historyArtistsReturning.toLowerCase()} ${detailPercent(100 - spreadNewShare)}',
        spokenValue: spreadNewShare == null
            ? '${s.historySpreadLabel}, ${detailPercent(spreadTopShare)}'
            : '${s.historySpreadLabel}, ${detailPercent(spreadTopShare)}, ${s.historyNewArtists} ${detailPercent(spreadNewShare)}, ${s.historyArtistsReturning} ${detailPercent(100 - spreadNewShare)}',
      ),
    tile(
      s.historyCosmos,
      '${core.uniqueTracks}',
      Symbols.auto_awesome,
      () => $push(historyCosmosRoute),
      metric: true,
      detail: s.historyTracks,
      spokenValue: s.historyUniqueTracksCount(core.uniqueTracks),
    ),
    tile(
      s.historyCalendar,
      '${core.activeDays}',
      Symbols.calendar_month,
      () => $push(historyCalendarRoute),
      metric: true,
      detail: s.historyActiveDays,
      spokenValue: s.historyDaysCount(core.activeDays),
    ),
    tile(
      s.historyTimeline,
      s.historyOpenTimeline,
      Symbols.photo_library,
      () => view._timeline(context),
    ),
    if (data != null) ...[
      tile(
        s.historyClock,
        formatHourLabel(data.peakHour),
        Symbols.schedule,
        () => $push(historyClockRoute),
        detail: s.historyPeakHour,
        metric: true,
      ),
      tile(
        s.historyTaste,
        world == null
            ? s.historySoundWorlds
            : historyWorldName(context, world.sectorId),
        Symbols.equalizer,
        () => $push(historyTasteRoute),
        detail: world == null ? null : formatPercent(world.sharePct),
      ),
      tile(
        s.historyHabits,
        formatPercent(
          core.plays > 0 ? core.completedPlays * 100 / core.plays : 0.0,
        ),
        Symbols.done_all,
        () => $push(historyHabitsRoute),
        detail: s.historyCompletionRate,
        metric: true,
      ),
    ] else
      view.pending,
    if (view.onRefresh case final refresh?)
      tile(
        s.historyListening,
        view.refreshing ? s.historyLoading : s.refresh,
        Symbols.refresh,
        refresh,
      ),
    if (view.refreshError != null)
      HistoryRawStateBanner(error: view.refreshError, onRetry: view.onRefresh),
  ];
}
