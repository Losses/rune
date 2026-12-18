import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../utils/router/router_aware_flyout_controller.dart';
import '../widgets/cosmos_sidebar.dart';
import '../widgets/history_charts.dart';
import '../widgets/history_interaction.dart';
import 'cosmos_controller.dart';
import '../widgets/history_metro.dart';
import 'cosmos_icon.dart';
import 'cosmos_map.dart';

String _lensName(BuildContext context, CosmosLens lens) {
  final s = S.of(context);
  return switch (lens) {
    CosmosLens.semantic => s.historyLensSemantic,
    CosmosLens.instruments => s.historyLensInstruments,
    CosmosLens.mood => s.historyLensMood,
    CosmosLens.time => s.historyLensTimeOfDay,
  };
}

/// Visible and spoken values come from the same selected recording.
String cosmosSelection(BuildContext context, CosmosController c) {
  final s = S.of(context);
  final id = c.map.id(c.selected);
  final track = c.track;
  final title = c.title(id);
  final artist = c.artist(id);
  final world = c.map.world(c.selected);
  return [
    if (title != null && title.isNotEmpty)
      title
    else if (c.loadingTracks)
      s.historyLoading
    else
      '${s.historyTrack} $id',
    if (artist != null && artist.isNotEmpty) artist,
    if (track != null && track.album.isNotEmpty) track.album,
    if (world != null)
      historyWorldName(context, world)
    else
      s.historyCosmosListening,
    s.historyPlaysCount(c.map.plays(c.selected)),
  ].join(' · ');
}

/// The current track stays separate from the rail and its drill-down pages.
class CosmosIdentity extends StatefulWidget {
  const CosmosIdentity({
    super.key,
    required this.controller,
    required this.onOpen,
    required this.onPlay,
    required this.short,
  });

  final CosmosController controller;
  final VoidCallback? onOpen;
  final VoidCallback? onPlay;
  final bool short;

  @override
  State<CosmosIdentity> createState() => _CosmosIdentityState();
}

class _CosmosIdentityState extends State<CosmosIdentity> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final c = widget.controller;
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final id = c.map.id(c.selected);
    final track = c.track;
    final label = cosmosSelection(context, c);
    final title = c.title(id);
    final name = title != null && title.isNotEmpty
        ? title
        : c.loadingTracks
        ? s.historyLoading
        : '${s.historyTrack} $id';
    final artist = c.artist(id) ?? '', album = track?.album ?? '';
    final body = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          name,
          style: m.type(
            widget.short ? 18 : 30,
            weight: FontWeight.w300,
            height: 1.1,
            color: _hover ? m.accent : m.ink,
          ),
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
        ),
        if (!widget.short && (artist.isNotEmpty || album.isNotEmpty)) ...[
          const SizedBox(height: 4),
          Text.rich(
            TextSpan(
              style: m.type(13, color: m.secondary),
              children: [
                TextSpan(text: artist),
                if (artist.isNotEmpty && album.isNotEmpty)
                  const WidgetSpan(child: SizedBox(width: 10)),
                if (album.isNotEmpty)
                  TextSpan(
                    text: album,
                    style: TextStyle(color: m.muted),
                  ),
              ],
            ),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
        ],
      ],
    );
    return Semantics(
      liveRegion: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.onOpen == null)
            Semantics(
              header: true,
              label: label,
              excludeSemantics: true,
              child: body,
            )
          else
            HistoryAction(
              label: label,
              header: true,
              hint: s.historyOpenTrackDetails,
              tooltip: label,
              showHoverDecoration: false,
              onHover: (v) => setState(() => _hover = v),
              onPressed: widget.onOpen!,
              child: Align(
                alignment: AlignmentDirectional.centerStart,
                widthFactor: 1,
                heightFactor: 1,
                child: body,
              ),
            ),
          if (!widget.short && widget.onPlay != null) ...[
            const SizedBox(height: 3),
            _MapButton(
              label: '${s.play} $name',
              caption: s.play,
              icon: Symbols.play_arrow,
              glyph: CosmosGlyph.play,
              onPressed: widget.onPlay,
            ),
          ],
        ],
      ),
    );
  }
}

class _Choice {
  const _Choice(this.title, this.icon, this.activate, {this.selected});
  final String title;
  final IconData icon;
  final VoidCallback activate;
  final bool? selected;
}

/// Bottom controls condense into one Rune flyout on band-size screens.
class CosmosControls extends StatelessWidget {
  const CosmosControls({
    super.key,
    required this.controller,
    required this.yaw,
    required this.center,
    required this.zoom,
    required this.showViews,
    required this.compact,
    required this.onOpen,
    required this.onPlay,
  });

  final CosmosController controller;
  final ValueNotifier<double> yaw;
  final VoidCallback center;
  final ValueChanged<double> zoom;
  final bool showViews, compact;
  final VoidCallback? onOpen, onPlay;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    final s = S.of(context);
    final views = [
      for (final mode in CosmosSidebarMode.values)
        _Choice(
          CosmosSidebar.modeTitle(context, mode),
          CosmosSidebar.modeIcon(mode),
          () => c.sidebar.selectMode(mode),
          selected: !c.sidebar.showingHome && c.sidebar.mode == mode,
        ),
    ];
    final lenses = [
      if (c.map.analyzed > 0)
        for (final lens in CosmosLens.values)
          _Choice(
            _lensName(context, lens),
            [
              Symbols.scatter_plot,
              Symbols.piano,
              Symbols.mood,
              Symbols.schedule,
            ][lens.index],
            () => c.changeLens(lens),
            selected: lens == c.lens,
          ),
    ];
    final centerMap = _Choice(
      s.historyCosmosCenter,
      Symbols.my_location,
      center,
    );
    final zoomIn = _Choice(
      s.historyCosmosZoomIn,
      Symbols.zoom_in,
      () => zoom(1.25),
    );
    final zoomOut = _Choice(
      s.historyCosmosZoomOut,
      Symbols.zoom_out,
      () => zoom(.8),
    );
    final previous = _Choice(
      s.historyCosmosPreviousStop,
      Symbols.skip_previous,
      () => c.move(-1),
    );
    final next = _Choice(
      s.historyCosmosNextStop,
      Symbols.skip_next,
      () => c.move(1),
    );
    final canBack = c.stops.isNotEmpty && c.stop > 0;
    final canForward = c.stops.isNotEmpty && c.stop + 1 < c.stops.length;
    return LayoutBuilder(
      builder: (context, constraints) {
        final w = constraints.maxWidth;
        final h = constraints.maxHeight;
        final count =
            (showViews ? 1 : 0) +
            (c.stops.isEmpty ? 0 : 2) +
            1 +
            (lenses.isEmpty ? 0 : 1);
        final merged =
            compact ||
            (lenses.isEmpty && w < 6 * historyActionExtent) ||
            w < historyActionExtent * count;
        if (merged) {
          return _MapFlyout(
            label: s.historyCosmosControls,
            icon: Symbols.more_horiz,
            choices: [
              if (showViews) ...views,
              if (onOpen != null)
                _Choice(s.historyOpenTrackDetails, Symbols.info, onOpen!),
              if (onPlay != null) _Choice(s.play, Symbols.play_arrow, onPlay!),
              if (canBack) previous,
              if (canForward) next,
              ...lenses,
              centerMap,
              zoomIn,
              zoomOut,
            ],
          );
        }
        final lensLabel =
            '${s.historyCosmosLens} · ${_lensName(context, c.lens)}';
        final scale = MediaQuery.textScalerOf(context).scale(11) / 11;
        // Spend spare width on spacing only after all actions fit. A 320 px
        // viewport with a folded route has exactly four 48 px targets.
        final gap = count <= 1
            ? 0.0
            : ((w - historyActionExtent * count) / (count - 1)).clamp(0.0, 4.0);
        final cell = math.min(
          (w - gap * (count - 1)) / count,
          64.0 * scale.clamp(1.0, 1.75),
        );
        final captions = cell >= 60 && h >= 50 + 16 * scale;
        final items = <Widget>[
          if (showViews)
            _MapFlyout(
              label: s.historyCosmosViews,
              icon: Symbols.menu,
              choices: views,
              caption: captions ? s.historyCosmosViews : null,
            ),
          if (c.stops.isNotEmpty) ...[
            _MapButton(
              label: previous.title,
              icon: previous.icon,
              glyph: CosmosGlyph.previous,
              caption: captions ? s.previous : null,
              onPressed: canBack ? previous.activate : null,
            ),
            _MapButton(
              label: next.title,
              icon: next.icon,
              glyph: CosmosGlyph.next,
              caption: captions ? s.next : null,
              onPressed: canForward ? next.activate : null,
            ),
          ],
          if (lenses.isNotEmpty)
            _MapFlyout(
              label: lensLabel,
              icon: Symbols.layers,
              choices: lenses,
              glyph: CosmosGlyph.lens,
              caption: captions ? _lensName(context, c.lens) : null,
            ),
          _MapButton(
            label: centerMap.title,
            icon: centerMap.icon,
            glyph: CosmosGlyph.compass,
            yaw: yaw,
            caption: captions ? s.historyCosmosCenterLabel : null,
            onPressed: centerMap.activate,
          ),
        ];
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (final (i, item) in items.indexed) ...[
              if (i > 0) SizedBox(width: gap),
              SizedBox(
                width: cell,
                child: HistoryEntrance(index: i + 1, child: item),
              ),
            ],
          ],
        );
      },
    );
  }
}

class _MapButton extends StatefulWidget {
  const _MapButton({
    required this.label,
    required this.icon,
    required this.onPressed,
    this.glyph,
    this.caption,
    this.expanded,
    this.yaw,
  });

  final String label;
  final IconData icon;
  final VoidCallback? onPressed;
  final CosmosGlyph? glyph;
  final String? caption;
  final bool? expanded;
  final ValueNotifier<double>? yaw;

  @override
  State<_MapButton> createState() => _MapButtonState();
}

class _MapButtonState extends State<_MapButton> {
  bool _hover = false;
  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final active = _hover || widget.expanded == true;
    final play = widget.glyph == CosmosGlyph.play;
    final disabled = widget.onPressed == null;
    final color = disabled ? m.faint : m.ink;
    final fill = active
        ? m.accent.withValues(alpha: .16)
        : m.plate.withValues(alpha: .60);
    final circle = Container(
      width: play ? 30 : 36,
      height: play ? 30 : 36,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        // A passing star or route must not look like part of the glyph.
        color: m.highContrast
            ? Color.alphaBlend(fill, m.plate.withValues(alpha: 1))
            : fill,
        border: Border.all(
          color: active
              ? m.accent
              : disabled
              ? m.faint
              : m.secondary,
          width: 1.5,
        ),
      ),
      child: widget.glyph == null
          ? Icon(widget.icon, size: 18, color: color)
          : CosmosIcon(widget.glyph!, color: color, yaw: widget.yaw),
    );
    final caption = Text(
      widget.caption?.toLowerCase() ?? '',
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: m.type(
        play ? 13 : 11,
        color: play || active
            ? color
            : disabled
            ? m.faint
            : m.muted,
      ),
    );
    final child = play
        ? Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              circle,
              const SizedBox(width: 10),
              Flexible(child: caption),
            ],
          )
        : Column(
            mainAxisSize: MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              circle,
              if (widget.caption != null) ...[
                const SizedBox(height: 5),
                caption,
              ],
            ],
          );
    if (disabled) {
      return Semantics(
        button: true,
        enabled: false,
        label: widget.label,
        excludeSemantics: true,
        child: child,
      );
    }
    return HistoryAction(
      label: widget.label,
      tooltip: widget.label,
      expanded: widget.expanded,
      showHoverDecoration: false,
      onHover: (v) => setState(() => _hover = v),
      onPressed: widget.onPressed!,
      child: child,
    );
  }
}

class _MapFlyout extends StatefulWidget {
  const _MapFlyout({
    required this.label,
    required this.icon,
    required this.choices,
    this.glyph,
    this.caption,
  });

  final String label;
  final IconData icon;
  final List<_Choice> choices;
  final CosmosGlyph? glyph;
  final String? caption;

  @override
  State<_MapFlyout> createState() => _MapFlyoutState();
}

class _MapFlyoutState extends State<_MapFlyout> {
  final _flyout = RouterAwareFlyoutController();
  bool _opening = false;

  @override
  void dispose() {
    _flyout.dispose();
    super.dispose();
  }

  Future<void> _open() async {
    if (_opening) return;
    setState(() => _opening = true);
    final choices = widget.choices;
    final lens = widget.glyph == CosmosGlyph.lens;
    final reduce =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    // The compact menu combines independent actions and active lenses.
    // Start at its first action so no categories are initially scrolled away.
    final selected = lens
        ? choices.indexWhere((choice) => choice.selected == true)
        : 0;
    final title = widget.label;
    // Fluent's default barrier exposes an unnamed full-screen button. Keep
    // outside taps for pointers and give screen readers a named dismiss action.
    final barrier = TapGestureRecognizer();
    ModalRoute<Object?>? route;
    void dismiss() {
      final active = route;
      if (active != null && active.isCurrent) active.navigator?.pop();
    }

    barrier.onTap = dismiss;
    try {
      final action = await _flyout.showFlyout<VoidCallback>(
        navigatorKey: Navigator.of(context, rootNavigator: true),
        barrierRecognizer: barrier,
        barrierColor: FluentTheme.of(context).resources.smokeFillColorDefault,
        placementMode: FlyoutPlacementMode.topLeft,
        transitionDuration: reduce
            ? Duration.zero
            : const Duration(milliseconds: 180),
        builder: (context) {
          route = ModalRoute.of(context);
          final viewport = MediaQuery.sizeOf(context);
          final width = math.min(
            lens
                ? math.max(200.0, MediaQuery.textScalerOf(context).scale(190))
                : 272.0,
            math.max(0.0, viewport.width - 16),
          );
          // A portrait Band can leave less than 80 px for the row. Preserve
          // the icon gutter on larger displays and the full target everywhere.
          final theme = FluentTheme.of(context);
          final labelStyle = width < 116
              ? theme.typography.caption?.copyWith(
                  color: theme.resources.textFillColorPrimary,
                  fontWeight: MediaQuery.highContrastOf(context)
                      ? FontWeight.w600
                      : null,
                )
              : null;
          return Semantics(
            namesRoute: true,
            label: title,
            onDismiss: dismiss,
            child: FocusTraversalGroup(
              policy: WidgetOrderTraversalPolicy(),
              child: Shortcuts(
                shortcuts: const {
                  SingleActivator(LogicalKeyboardKey.arrowDown):
                      NextFocusIntent(),
                  SingleActivator(LogicalKeyboardKey.arrowUp):
                      PreviousFocusIntent(),
                },
                child: MenuFlyout(
                  constraints: BoxConstraints(
                    minWidth: lens ? width : 0,
                    maxWidth: width,
                    maxHeight: math.max(1.0, viewport.height - 16),
                  ),
                  items: [
                    for (final (index, choice) in choices.indexed)
                      MenuFlyoutItemBuilder(
                        builder: (context) => Padding(
                          padding: width >= 152
                              ? MenuFlyout.itemsPadding
                              : EdgeInsets.zero,
                          child: FlyoutListTile(
                            autofocus: index == math.max(0, selected),
                            icon: width >= 152 ? Icon(choice.icon) : null,
                            semanticLabel: choice.title,
                            selected: choice.selected == true,
                            // FlyoutListTile merges its descendants. Put
                            // the role and selection inside that boundary
                            // so label, focus and action share one node.
                            text: Semantics(
                              button: true,
                              selected: choice.selected,
                              excludeSemantics: true,
                              child: ConstrainedBox(
                                constraints: const BoxConstraints(
                                  minHeight: 40,
                                ),
                                child: Align(
                                  alignment: AlignmentDirectional.centerStart,
                                  widthFactor: 1,
                                  heightFactor: 1,
                                  child: Text(
                                    width < 152 &&
                                            choice.icon == Symbols.my_location
                                        ? S.of(context).historyCosmosCenterLabel
                                        : choice.title,
                                    style: labelStyle,
                                    maxLines: width < 152 ? 5 : 2,
                                    softWrap: true,
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                ),
                              ),
                            ),
                            onPressed: () =>
                                Navigator.of(context).pop(choice.activate),
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          );
        },
      );
      if (mounted) action?.call();
    } finally {
      final closing = route;
      if (closing == null) {
        barrier.dispose();
      } else {
        closing.completed.whenComplete(barrier.dispose);
      }
      if (mounted) setState(() => _opening = false);
    }
  }

  @override
  Widget build(BuildContext context) => FlyoutTarget(
    controller: _flyout.controller,
    child: _MapButton(
      label: widget.label,
      icon: widget.icon,
      glyph: widget.glyph,
      caption: widget.caption,
      onPressed: _open,
      expanded: _opening,
    ),
  );
}
