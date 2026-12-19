part of '../history_entity.dart';

/// On first open each section follows the sheet with a short stagger. A
/// linked entity replaces the contents in place, leaving the back button still.
class _MoveIn extends StatelessWidget {
  const _MoveIn({
    super.key,
    required this.motion,
    this.index = 0,
    required this.child,
  });
  final _Motion motion;
  final int index;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context)) {
      return child;
    }
    final enter = motion == _Motion.enter;
    final delay = enter ? 40 * index.clamp(0, 3) : 0;
    final milliseconds = enter ? 420 + delay : 300;
    final offset = switch (motion) {
      _Motion.enter => 60.0,
      _Motion.push => 48.0,
      _Motion.pop => -48.0,
    };
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0, end: 1),
      duration: Duration(milliseconds: milliseconds),
      curve: Interval(delay / milliseconds, 1, curve: HistoryMetro.ease),
      child: RepaintBoundary(child: child),
      builder: (_, t, child) => Transform.translate(
        offset: Offset(offset * (1 - t), 0),
        child: Opacity(opacity: t, alwaysIncludeSemantics: true, child: child),
      ),
    );
  }
}

class _EntityHeader extends StatelessWidget {
  const _EntityHeader({
    required this.name,
    required this.title,
    required this.motion,
    required this.visit,
    required this.color,
    required this.edge,
    required this.compact,
    required this.short,
    required this.focus,
    required this.label,
    required this.onBack,
  });
  final String name;
  final String title;
  final _Motion motion;
  final _Visit? visit;
  final Color color;
  final double edge;
  final bool compact;
  final bool short;
  final FocusNode focus;
  final String label;
  final VoidCallback onBack;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final foreground = historyOnColor(color);
    final size = short
        ? 22.0
        : compact
        ? 32.0
        : 40.0;
    final scaler = MediaQuery.textScalerOf(context);
    final back = _CircleButton(
      icon: _Symbol.back,
      focusNode: focus,
      label: label,
      onPressed: onBack,
      foreground: foreground,
    );
    return ColoredBox(
      color: color,
      child: ConstrainedBox(
        constraints: BoxConstraints(
          minHeight: short
              ? 60
              : compact
              ? 112
              : 132,
        ),
        child: Padding(
          padding: EdgeInsetsDirectional.fromSTEB(
            edge - 6,
            short ? 6 : 12,
            edge,
            short
                ? 6
                : compact
                ? 14
                : 18,
          ),
          child: LayoutBuilder(
            builder: (context, bounds) {
              final stack = bounds.maxWidth < 58 + scaler.scale(size) * 3.25;
              Widget heading = Semantics(
                header: true,
                container: true,
                liveRegion: motion != _Motion.enter,
                label: '$title, $name',
                excludeSemantics: true,
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      title.toUpperCase(),
                      style: m.type(
                        12,
                        weight: FontWeight.w600,
                        tracking: .08,
                        color: foreground.withValues(
                          alpha: m.highContrast ? 1 : .88,
                        ),
                      ),
                    ),
                    const SizedBox(height: 2),
                    Tooltip(
                      message: name,
                      child: Text(
                        name,
                        maxLines: stack ? 3 : 1,
                        overflow: TextOverflow.ellipsis,
                        style: m.type(
                          size,
                          weight: FontWeight.w200,
                          height: 1.05,
                          tracking: -.02,
                          color: foreground,
                        ),
                      ),
                    ),
                  ],
                ),
              );
              if (motion != _Motion.enter) {
                heading = _MoveIn(
                  key: ObjectKey(visit),
                  motion: motion,
                  child: heading,
                );
              }
              if (stack) {
                return Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    back,
                    Padding(
                      padding: const EdgeInsetsDirectional.only(start: 6),
                      child: heading,
                    ),
                  ],
                );
              }
              return Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  back,
                  const SizedBox(width: 10),
                  Expanded(child: heading),
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}

class _Links {
  const _Links({
    required this.open,
    required this.source,
    required this.sourceFocus,
  });

  final void Function(HistoryEntityKindSignal, HistoryRelatedEntityItem) open;
  final HistoryEntityRefSignal? source;
  final FocusNode sourceFocus;

  Widget link({
    required HistoryRelatedEntityItem item,
    required HistoryEntityKindSignal kind,
    required String label,
    required Widget child,
    bool reveal = false,
  }) => HistoryAction(
    label: label,
    tooltip: item.name,
    reveal: reveal,
    focusNode: source?.kind == kind && source?.key == item.key
        ? sourceFocus
        : null,
    onPressed: () => open(kind, item),
    child: child,
  );
}

class _Identity extends StatelessWidget {
  const _Identity({
    required this.name,
    required this.parameter,
    required this.report,
    required this.color,
    required this.links,
    required this.actions,
    required this.short,
  });
  final String name;
  final HistoryEntityParameter parameter;
  final HistoryEntityFlyoutResponse report;
  final Color color;
  final _Links links;
  final Widget? actions;
  final bool short;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final scaler = MediaQuery.textScalerOf(context);
    final world = report.soundWorld;
    final isArtist = parameter.kind == HistoryEntityKindSignal.artist;
    final isTrack = parameter.kind == HistoryEntityKindSignal.track;
    final relationStyle = m.type(
      14,
      weight: FontWeight.w300,
      color: m.secondary,
    );
    Widget relation(String preposition, Widget value) {
      final label = Text(
        preposition,
        style: m.type(13, weight: FontWeight.w300, color: m.muted),
      );
      return LayoutBuilder(
        builder: (context, bounds) {
          // A translated prefix can be wider than the two Latin letters.
          if (bounds.maxWidth < scaler.scale(135)) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [label, value],
            );
          }
          return Row(
            children: [
              ConstrainedBox(
                constraints: BoxConstraints(
                  minWidth: scaler.scale(22),
                  maxWidth: bounds.maxWidth * .35,
                ),
                child: label,
              ),
              const SizedBox(width: 10),
              Expanded(child: value),
            ],
          );
        },
      );
    }

    final desktop = switch (defaultTargetPlatform) {
      TargetPlatform.windows ||
      TargetPlatform.macOS ||
      TargetPlatform.linux => true,
      _ => false,
    };
    final compactLinks =
        desktop &&
        !MediaQuery.accessibleNavigationOf(context) &&
        MediaQuery.sizeOf(context).width >= 440 &&
        scaler.scale(18) <= 21;
    Widget link(HistoryRelatedEntityItem item, HistoryEntityKindSignal kind) {
      final artist = kind == HistoryEntityKindSignal.artist;
      final prefix = artist ? s.historyEntityBy : s.historyEntityOn;
      final label = artist ? s.historyArtist : s.historyAlbum;
      final button = links.link(
        item: item,
        kind: kind,
        label: '$label, ${item.name}',
        child: relation(
          prefix,
          Text(
            item.name,
            maxLines: compactLinks ? 1 : 2,
            overflow: TextOverflow.ellipsis,
            style: m.type(18, weight: FontWeight.w300),
          ),
        ),
      );
      if (!compactLinks) return button;
      return ConstrainedBox(
        constraints: BoxConstraints(maxHeight: scaler.scale(18) * 1.4 + 6),
        child: button,
      );
    }

    final identity = Padding(
      padding: const EdgeInsets.only(top: 2),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (isArtist)
            Text(
              s.historyEntityCatalog(
                report.albumCount ?? report.albums.length,
                report.trackCount ?? report.topTracks.length,
              ),
              style: relationStyle,
            )
          else
            for (final artist in report.artists)
              link(artist, HistoryEntityKindSignal.artist),
          if (isTrack)
            for (final album in report.albums)
              link(album, HistoryEntityKindSignal.album),
          if (world != null && world.isNotEmpty) ...[
            if (isArtist) const SizedBox(height: 6),
            MergeSemantics(
              child: relation(
                s.historyEntityIn,
                Row(
                  children: [
                    SizedBox.square(
                      dimension: 9,
                      child: ColoredBox(color: color),
                    ),
                    const SizedBox(width: 7),
                    Expanded(
                      child: Text(
                        historyWorldName(context, world),
                        style: relationStyle,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ],
          if (actions != null) ...[const SizedBox(height: 5), actions!],
        ],
      ),
    );
    return LayoutBuilder(
      builder: (context, bounds) {
        final gap = short ? 10.0 : 20.0;
        final side = bounds.maxWidth.clamp(0.0, short ? 56.0 : 112.0);
        final sleeve = HistoryArtwork(
          title: name,
          artist: report.artists.firstOrNull?.name,
          album: report.albums.firstOrNull?.name,
          size: side,
          entityKey: parameter.key,
          kind: parameter.kind,
          coverArtUuid: parameter.coverArtUuid,
        );
        if (bounds.maxWidth - side - gap < scaler.scale(148)) {
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Align(alignment: AlignmentDirectional.centerStart, child: sleeve),
              const SizedBox(height: 10),
              identity,
            ],
          );
        }
        return Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            sleeve,
            SizedBox(width: gap),
            Expanded(child: identity),
          ],
        );
      },
    );
  }
}

class _Actions extends StatelessWidget {
  const _Actions({
    required this.track,
    required this.onPlay,
    required this.onLocate,
    required this.busy,
  });
  final String track;
  final VoidCallback? onPlay;
  final VoidCallback onLocate;
  final bool busy;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final canPlay =
        onPlay != null &&
        historyPlaybackAvailable(context) &&
        libraryRequestAvailable(
          context,
          (snapshot) => snapshot.historyArtworkRequest,
          listen: true,
        );
    final canLocate = libraryRequestAvailable(
      context,
      (snapshot) => snapshot.cosmosInitRequest,
      listen: true,
    );
    return Wrap(
      spacing: 20,
      children: [
        if (canPlay)
          _CircleButton(
            icon: _Symbol.play,
            busy: busy,
            text: s.play,
            label: '${busy ? s.historyLoading : s.play}, $track',
            onPressed: onPlay!,
          ),
        if (canLocate)
          _CircleButton(
            icon: _Symbol.locate,
            text: s.historyCosmos,
            label: '${s.historyLocateInCosmos}, $track',
            onPressed: onLocate,
          ),
      ],
    );
  }
}

enum _Symbol { back, play, locate }

class _CircleButton extends StatefulWidget {
  const _CircleButton({
    required this.icon,
    required this.label,
    required this.onPressed,
    this.foreground,
    this.focusNode,
    this.text,
    this.busy = false,
  });

  final _Symbol icon;
  final String label;
  final String? text;
  final Color? foreground;
  final FocusNode? focusNode;
  final VoidCallback onPressed;
  final bool busy;

  @override
  State<_CircleButton> createState() => _CircleButtonState();
}

class _CircleButtonState extends State<_CircleButton> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final back = widget.icon == _Symbol.back;
    final color = widget.foreground ?? (_hover ? m.accent : m.ink);
    final circle = Container(
      width: back ? 36 : 30,
      height: back ? 36 : 30,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        border: Border.all(
          color: back || _hover || !m.dark || m.highContrast
              ? color
              : m.ink.withValues(alpha: .82),
          width: m.highContrast ? 2 : 1,
        ),
        color: _hover ? color.withValues(alpha: .18) : null,
      ),
      child: widget.busy
          ? const SizedBox.square(
              dimension: 14,
              child: ProgressRing(strokeWidth: 2),
            )
          : CustomPaint(
              size: const Size.square(16),
              painter: _Glyph(widget.icon, color, Directionality.of(context)),
            ),
    );
    return HistoryAction(
      label: widget.label,
      tooltip: widget.label,
      focusNode: widget.focusNode,
      onHover: (hover) => setState(() => _hover = hover),
      onPressed: widget.onPressed,
      child: back
          ? Center(widthFactor: 1, heightFactor: 1, child: circle)
          : Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                circle,
                const SizedBox(width: 10),
                Flexible(
                  child: Text(widget.text!, style: m.type(13.5, color: color)),
                ),
              ],
            ),
    );
  }
}

// These three fine-line glyphs share the prototype's 16 px view box. Font
// substitutions on desktop and on the band must not move their baselines.
class _Glyph extends CustomPainter {
  const _Glyph(this.icon, this.color, this.direction);
  final _Symbol icon;
  final Color color;
  final TextDirection direction;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.translate(size.width / 2, size.height / 2);
    final ink = Paint()
      ..color = color
      ..style = PaintingStyle.stroke;
    final path = Path();
    switch (icon) {
      case _Symbol.back:
        if (direction == TextDirection.rtl) canvas.scale(-1, 1);
        ink.strokeWidth = 1.6;
        path
          ..moveTo(6, 0)
          ..lineTo(-5, 0)
          ..moveTo(-1, -4.5)
          ..lineTo(-5.5, 0)
          ..lineTo(-1, 4.5);
      case _Symbol.play:
        ink.style = PaintingStyle.fill;
        path
          ..moveTo(-2, -4)
          ..lineTo(5, 0)
          ..lineTo(-2, 4)
          ..close();
      case _Symbol.locate:
        ink.strokeWidth = 1.125;
        canvas.drawCircle(Offset.zero, 4.375, ink);
        path
          ..moveTo(0, -6.25)
          ..lineTo(0, -3.75)
          ..moveTo(0, 3.75)
          ..lineTo(0, 6.25)
          ..moveTo(-6.25, 0)
          ..lineTo(-3.75, 0)
          ..moveTo(3.75, 0)
          ..lineTo(6.25, 0);
    }
    canvas.drawPath(path, ink);
  }

  @override
  bool shouldRepaint(_Glyph old) =>
      old.icon != icon || old.color != color || old.direction != direction;
}

class _Albums extends StatelessWidget {
  const _Albums({required this.items, required this.links});
  final List<HistoryRelatedEntityItem> items;
  final _Links links;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final format = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    final minSide = MediaQuery.textScalerOf(context).scale(76.0);
    return HistoryEntitySection(
      title: s.historyAlbums,
      child: LayoutBuilder(
        builder: (context, constraints) {
          final width = constraints.maxWidth;
          final cols = ((width + 8) / (minSide + 8)).floor().clamp(1, 4);
          final side = (width - (cols - 1) * 8) / cols;
          return Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final album in items.take(8))
                links.link(
                  item: album,
                  kind: HistoryEntityKindSignal.album,
                  reveal: true,
                  label:
                      '${s.historyAlbum}, ${album.name}, ${s.historyPlaysCount(album.plays)}',
                  child: SizedBox.square(
                    dimension: side,
                    child: Stack(
                      alignment: AlignmentDirectional.bottomStart,
                      children: [
                        HistoryArtwork(
                          title: album.name,
                          kind: HistoryEntityKindSignal.album,
                          entityKey: album.key,
                          size: side,
                        ),
                        ColoredBox(
                          color: m.artworkCaption,
                          child: Padding(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 6,
                              vertical: 3,
                            ),
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: Text(
                                format.format(album.plays),
                                style: m.type(12, color: m.ink, tabular: true),
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
            ],
          );
        },
      ),
    );
  }
}

class _Tracks extends StatelessWidget {
  const _Tracks({
    required this.report,
    required this.color,
    required this.links,
  });
  final HistoryEntityFlyoutResponse report;
  final Color color;
  final _Links links;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final format = NumberFormat.decimalPattern(
      verifiedHistoryDateLocale(context),
    );
    final first = report.topTracks.first;
    final tracks = report.topTracks.take(
      report.entity.kind == HistoryEntityKindSignal.album ? 12 : 8,
    );
    return HistoryEntitySection(
      title: s.historyTracks,
      claim: s.historyEntityTopTrackShare(
        first.name,
        historyEntityPercent(first.plays, report.plays),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final track in tracks) _row(context, m, format, track, first),
        ],
      ),
    );
  }

  Widget _row(
    BuildContext context,
    HistoryMetro m,
    NumberFormat format,
    HistoryRelatedEntityItem track,
    HistoryRelatedEntityItem first,
  ) {
    final s = S.of(context);
    final completed = track.completedPlays;
    final note = completed == null
        ? null
        : s.historyEntityFinishedShare(
            historyEntityPercent(completed, track.plays),
          );
    final fraction = first.plays == 0
        ? 0.0
        : (track.plays / first.plays).clamp(0.0, 1.0);
    final scale = MediaQuery.textScalerOf(context).scale(16) / 16;
    return links.link(
      item: track,
      kind: HistoryEntityKindSignal.track,
      label: [
        s.historyTrack,
        track.name,
        s.historyPlaysCount(track.plays),
        ?note,
      ].join(', '),
      child: Column(
        mainAxisAlignment: MainAxisAlignment.center,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          LayoutBuilder(
            builder: (context, bounds) {
              final title = Text(
                track.name,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: m.type(16),
              );
              final plays = Text(
                format.format(track.plays),
                style: m.type(14, tabular: true, color: m.secondary),
              );
              final hint = note == null
                  ? null
                  : Text(note, style: m.type(12, color: m.muted));
              if (bounds.maxWidth < 240 * scale) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    title,
                    Wrap(spacing: 8, children: [?hint, plays]),
                  ],
                );
              }
              return Row(
                crossAxisAlignment: CrossAxisAlignment.baseline,
                textBaseline: TextBaseline.alphabetic,
                children: [
                  Expanded(
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.baseline,
                      textBaseline: TextBaseline.alphabetic,
                      children: [
                        Flexible(child: title),
                        if (hint != null) ...[const SizedBox(width: 8), hint],
                      ],
                    ),
                  ),
                  const SizedBox(width: 8),
                  plays,
                ],
              );
            },
          ),
          const SizedBox(height: 5),
          FractionallySizedBox(
            alignment: AlignmentDirectional.centerStart,
            widthFactor: fraction,
            child: SizedBox(
              height: 6,
              child: ColoredBox(color: identical(track, first) ? color : m.bar),
            ),
          ),
        ],
      ),
    );
  }
}
