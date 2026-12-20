import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../utils/router/history.dart';
import '../../../utils/router/local_state_route_entry.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/router/navigation_history.dart';
import '../history_route_parameters.dart';
import 'history_metro.dart';
import 'history_raw_widgets.dart';

/// The folded strip and Explore page both navigate to these three browsers.
enum CosmosSidebarMode { nearby, routes, journeys }

/// Keeps Cosmos' temporary views in Rune's back stack. Folding the panel
/// preserves the visible map and the last browser, while changing mode drops
/// the previous browser's detail entry.
class CosmosSidebarController extends ChangeNotifier {
  CosmosSidebarController({
    CosmosSidebarMode initialMode = CosmosSidebarMode.nearby,
    bool openInitially = false,
    NavigationHistory? history,
  }) : _mode = initialMode,
       _history = history ?? $history {
    if (openInitially) openPanel(initialMode);
  }

  final NavigationHistory _history;
  CosmosSidebarMode _mode;
  bool _home = true;
  bool _isPanelOpen = false;
  bool _editing = false;
  int _categoryRevision = 0;

  /// A category press starts at its first stop. Folding or restoring the
  /// browser with the grip leaves the current path and camera alone.
  int get categoryRevision => _categoryRevision;

  String? _selectedItemId;
  LocalStateRouteEntry? _panelEntry;
  LocalStateRouteEntry? _detailEntry;
  bool _disposed = false;

  CosmosSidebarMode get mode => _mode;
  bool get isPanelOpen => _isPanelOpen;
  bool get showingHome => _home;
  bool get editingTraits => _editing;
  String? get selectedItemId => _selectedItemId;

  /// Zero for the strip, one for a browser and two for its nested view.
  int get level => !_isPanelOpen ? 0 : (_detailEntry == null ? 1 : 2);

  /// Opens the supplied category. With no category the grip restores the
  /// current view, which is Explore until the first category is chosen.
  void openPanel([CosmosSidebarMode? mode]) {
    if (_disposed) return;
    if (mode != null) {
      if (_isPanelOpen && !_home && _mode == mode && !_editing) return;
      _clearDetail();
      _mode = mode;
      _home = false;
    } else if (_isPanelOpen) {
      return;
    }
    _isPanelOpen = true;
    _pushPanelEntry();
    if (_editing) _pushDetailEntry();
    notifyListeners();
  }

  /// Shows the three categories without disturbing the active map path.
  void showHome() {
    if (_disposed || _home) return;
    _clearDetail();
    _home = true;
    notifyListeners();
  }

  /// A category button opens its page even if the map already uses that mode.
  void selectMode(CosmosSidebarMode mode) {
    if (_disposed) return;
    _categoryRevision++;
    if (_isPanelOpen && !_home && _mode == mode && !_editing) {
      notifyListeners();
    } else {
      openPanel(mode);
    }
  }

  void togglePanel() {
    if (_isPanelOpen) {
      collapseAll();
    } else {
      openPanel();
    }
  }

  /// Makes Escape close the editor before it folds the entire panel.
  void toggleTraits() {
    if (_disposed ||
        !_isPanelOpen ||
        _home ||
        _mode != CosmosSidebarMode.nearby) {
      return;
    }
    if (_editing) {
      _clearDetail();
    } else {
      _editing = true;
      _pushDetailEntry();
    }
    notifyListeners();
  }

  /// Opens the detail page on compact displays that can show only one list.
  void openDetail(String itemId) {
    if (_disposed || _mode == CosmosSidebarMode.nearby) return;
    if (_isPanelOpen && _selectedItemId == itemId) return;
    if (!_isPanelOpen) {
      _isPanelOpen = true;
      _pushPanelEntry();
    }
    _home = false;
    _selectedItemId = itemId;
    _pushDetailEntry();
    notifyListeners();
  }

  /// Steps back one level, leaving unrelated modal and local states intact.
  void stepBack() {
    if (_disposed || !_isPanelOpen) return;
    final expected = _detailEntry ?? _panelEntry;
    if (expected != null && identical(_history.current, expected)) {
      if (identical(_history, $history)) {
        $pop();
      } else {
        final (popped, entry) = _history.pop();
        if (popped && entry is LocalStateRouteEntry) entry.onPop();
      }
    } else if (_detailEntry != null) {
      _clearDetail();
      notifyListeners();
    } else {
      collapseAll();
    }
  }

  void close() => collapseAll();

  /// Remove an unavailable detail without popping a different route or
  /// opening a folded drawer.
  void dismissDetail() {
    if (_disposed || (!_editing && _selectedItemId == null)) return;
    _clearDetail();
    notifyListeners();
  }

  /// The grip folds the whole pane in one step, keeping the current category.
  void collapseAll() {
    if (_disposed || !_isPanelOpen) return;
    _clearDetail(keepEditor: true);
    _removePanelEntry();
    _isPanelOpen = false;
    notifyListeners();
  }

  void _pushPanelEntry() {
    if (_panelEntry != null && _history.history.contains(_panelEntry)) return;
    final entry = LocalStateRouteEntry(
      id: 'cosmos:panel',
      ownerRoute: historyCosmosRoute,
      onPop: () {
        _panelEntry = null;
        if (_disposed) return;
        _clearDetail();
        _isPanelOpen = false;
        notifyListeners();
      },
    );
    _panelEntry = entry;
    _history.pushLocalState(entry);
  }

  void _pushDetailEntry() {
    if (_detailEntry != null && _history.history.contains(_detailEntry)) return;
    final entry = LocalStateRouteEntry(
      id: 'cosmos:detail',
      ownerRoute: historyCosmosRoute,
      onPop: () {
        _detailEntry = null;
        if (_disposed) return;
        _selectedItemId = null;
        _editing = false;
        notifyListeners();
      },
    );
    _detailEntry = entry;
    _history.pushLocalState(entry);
  }

  void _clearDetail({bool keepEditor = false}) {
    final entry = _detailEntry;
    _detailEntry = null;
    _selectedItemId = null;
    if (!keepEditor) _editing = false;
    if (entry != null) _history.remove(entry);
  }

  void _removePanelEntry() {
    final entry = _panelEntry;
    _panelEntry = null;
    if (entry != null) _history.remove(entry);
  }

  @override
  void dispose() {
    _disposed = true;
    _clearDetail();
    _removePanelEntry();
    super.dispose();
  }
}

/// Shared geometry for the pane, the map's optical center and the pivot.
@immutable
class CosmosPaneLayout {
  const CosmosPaneLayout._(this.width, this.grip, this.mobile, this.open);

  /// Leave at least 360 logical pixels for the map on desktop. On a phone the
  /// opened pane covers the stage, so the underlying sky is centered again.
  factory CosmosPaneLayout.forSize(
    double width,
    double height, {
    required bool open,
    required bool twoColumns,
  }) {
    final mobile = width <= 760;
    final compact = width < 272 || height < 160;
    final grip = compact
        ? 0.0
        : mobile
        ? 24.0
        : 20.0;
    final available = math.max(0.0, width - grip);
    final panel = open
        ? mobile
              ? available
              : (available - 360).clamp(320.0, twoColumns ? 560.0 : 380.0)
        : compact
        ? 0.0
        : mobile
        ? 56.0
        : 64.0;
    return CosmosPaneLayout._(panel, grip, mobile, open);
  }

  final double width, grip;
  final bool mobile, open;

  bool get overlay => mobile && open;
  double get inset => overlay ? 0 : width + grip;
  double get rail => open ? 0 : inset;

  /// A very small slot cannot expose two independently scrollable lists.
  static bool drillDown(BuildContext context, double width, double height) =>
      width < 220 ||
      height < math.max(235.0, MediaQuery.textScalerOf(context).scale(130));
}

/// A single acrylic pane attached to the right edge. The icon strip is the
/// folded state of that same pane, so it disappears when a browser opens.
class CosmosSidebar extends StatelessWidget {
  const CosmosSidebar({
    super.key,
    required this.controller,
    required this.maxAvailableWidth,
    this.bodyBuilder,
    this.backFocus,
    this.panelScope,
    this.twoColumns = false,
    this.bottomInset = 0,
  });

  final CosmosSidebarController controller;
  final double maxAvailableWidth;
  final WidgetBuilder? bodyBuilder;
  final FocusNode? backFocus;
  final FocusScopeNode? panelScope;
  final bool twoColumns;
  final double bottomInset;

  /// Localized captions shared by the strip, Explore and the compact flyout.
  static String modeTitle(BuildContext context, CosmosSidebarMode mode) {
    final s = S.of(context);
    return switch (mode) {
      CosmosSidebarMode.nearby => s.historyNearby,
      CosmosSidebarMode.routes => s.historyRoutes,
      CosmosSidebarMode.journeys => s.historyJourneys,
    };
  }

  /// Match Rune's compact flyout icons.
  static IconData modeIcon(CosmosSidebarMode mode) => switch (mode) {
    CosmosSidebarMode.nearby => Symbols.explore,
    CosmosSidebarMode.routes => Symbols.route,
    CosmosSidebarMode.journeys => Symbols.timeline,
  };

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: controller,
    builder: (context, _) => LayoutBuilder(
      builder: (context, constraints) {
        final width = math.min(maxAvailableWidth, constraints.maxWidth);
        final height = constraints.maxHeight;
        final layout = CosmosPaneLayout.forSize(
          width,
          height,
          open: controller.isPanelOpen,
          twoColumns: twoColumns,
        );
        final reduced =
            MediaQuery.disableAnimationsOf(context) ||
            MediaQuery.accessibleNavigationOf(context);
        return TweenAnimationBuilder<double>(
          tween: Tween<double>(end: layout.width),
          curve: HistoryMetro.ease,
          duration: reduced ? Duration.zero : const Duration(milliseconds: 300),
          builder: (context, extent, child) {
            // Clip a fully laid out page. Relaying out the columns each
            // animation frame causes text to wrap while the grip is moving.
            final visible = math.min(width - layout.grip, extent);
            final hitWidth = layout.grip > 0 ? historyActionExtent : 0.0;
            final total = math.min(width, visible + hitWidth);
            if (total <= 0 || height <= 0) return const SizedBox.shrink();
            return SizedBox(
              width: total,
              height: height,
              child: Stack(
                children: [
                  Positioned(
                    right: 0,
                    top: 0,
                    bottom: 0,
                    width: visible + layout.grip,
                    child: const Acrylic(child: SizedBox.expand()),
                  ),
                  if (layout.grip > 0)
                    Positioned(
                      left: 0,
                      top: 0,
                      bottom: 0,
                      width: math.min(total, hitWidth),
                      child: _Grip(
                        controller: controller,
                        width: layout.grip,
                        offset: math.max(0, total - visible - layout.grip),
                      ),
                    ),
                  if (layout.width > 0)
                    Positioned(
                      right: 0,
                      top: 0,
                      bottom: 0,
                      width: visible,
                      child: ClipRect(
                        child: OverflowBox(
                          alignment: Alignment.centerLeft,
                          minWidth: layout.width,
                          maxWidth: layout.width,
                          child: child,
                        ),
                      ),
                    ),
                ],
              ),
            );
          },
          child: layout.width == 0
              ? null
              : FocusScope(
                  node: panelScope,
                  child: FocusTraversalGroup(
                    policy: OrderedTraversalPolicy(),
                    child: layout.open
                        ? _panel(context, layout, height)
                        : _categories(context, layout, height),
                  ),
                ),
        );
      },
    ),
  );

  Widget _categories(
    BuildContext context,
    CosmosPaneLayout layout,
    double height,
  ) {
    final strip = !layout.open;
    final offset = layout.mobile ? 76.0 : 90.0;
    return Semantics(
      container: true,
      explicitChildNodes: true,
      label: S.of(context).historyCosmosViews,
      child: SingleChildScrollView(
        primary: false,
        padding: EdgeInsets.only(
          left: 4,
          right: 4,
          top: strip
              ? offset.clamp(
                  0.0,
                  math.max(0.0, height - 3 * historyActionExtent),
                )
              : 4,
          bottom: (strip ? 4 : 16) + bottomInset,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final item in CosmosSidebarMode.values)
              if (strip)
                _Category(
                  item: item,
                  strip: strip,
                  active: !controller.showingHome && controller.mode == item,
                  onPressed: () => controller.selectMode(item),
                )
              else
                HistoryEntrance(
                  index: item.index,
                  child: _Category(
                    item: item,
                    strip: strip,
                    active: !controller.showingHome && controller.mode == item,
                    focusNode: item == CosmosSidebarMode.nearby
                        ? backFocus
                        : null,
                    onPressed: () => controller.selectMode(item),
                  ),
                ),
          ],
        ),
      ),
    );
  }

  Widget _panel(BuildContext context, CosmosPaneLayout layout, double height) {
    final m = HistoryMetro.of(context);
    final s = S.of(context);
    final mode = controller.mode;
    final home = controller.showingHome;
    final width = layout.width;
    final drill =
        controller.selectedItemId != null &&
        twoColumns &&
        CosmosPaneLayout.drillDown(context, width, height);
    final title = home ? s.explore : modeTitle(context, mode);
    final compact =
        height < 260 ||
        width < 230 ||
        MediaQuery.textScalerOf(context).scale(26) > 40;
    final top = compact
        ? 0.0
        : layout.mobile
        ? 20.0
        : 24.0;
    final gap = compact ? 0.0 : 20.0;
    final side = width < 220
        ? 4.0
        : layout.mobile
        ? 16.0
        : 20.0;
    final showClose = layout.grip == 0;
    final heading = math.min(
      height * .48,
      compact
          ? historyActionExtent
          : math.max(
              historyActionExtent,
              MediaQuery.textScalerOf(context).scale(layout.mobile ? 34 : 42) *
                  1.1,
            ),
    );
    final back = s.historyBackToMode(drill ? title : s.explore);
    final slots = (home ? 0 : 1) + (showClose ? 1 : 0);
    final actionWidth = math.min(
      historyActionExtent,
      width / math.max(1, slots),
    );
    final hasTitle = width - slots * actionWidth > 48;
    final stackTitle = !hasTitle && height >= 260;
    final headingText = Semantics(
      header: true,
      liveRegion: true,
      label: title,
      excludeSemantics: true,
      child: !hasTitle && !stackTitle
          ? const SizedBox.shrink()
          : Padding(
              padding: EdgeInsetsDirectional.only(
                start: home || stackTitle ? side : 4,
                end: side,
                bottom: stackTitle ? 8 : 0,
              ),
              child: HistoryEntrance(
                key: ValueKey(title),
                horizontal: true,
                child: Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    child: Text(
                      title,
                      maxLines: 1,
                      style: m.type(
                        compact
                            ? 20
                            : layout.mobile
                            ? 34
                            : 42,
                        weight: FontWeight.w300,
                        height: 1.1,
                        tracking: -.01,
                      ),
                    ),
                  ),
                ),
              ),
            ),
    );
    final showContent = !home && bodyBuilder != null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SizedBox(height: top),
        SizedBox(
          height: heading,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 4),
            child: Row(
              children: [
                if (!home)
                  Padding(
                    padding: EdgeInsetsDirectional.only(
                      start: hasTitle ? math.max(0, side - 12) : 0,
                    ),
                    child: HistoryAction(
                      label: back,
                      focusNode: backFocus,
                      tooltip: back,
                      onPressed: drill
                          ? controller.stepBack
                          : controller.showHome,
                      child: SizedBox(
                        width: actionWidth,
                        child: Padding(
                          padding: const EdgeInsets.all(6),
                          child: Center(
                            child: Icon(
                              Symbols.chevron_left,
                              size: 24,
                              color: m.secondary,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                if (stackTitle) const Spacer() else Expanded(child: headingText),
                if (showClose)
                  HistoryAction(
                    label: s.historyClosePanel,
                    tooltip: s.historyClosePanel,
                    onPressed: controller.collapseAll,
                    child: SizedBox(
                      width: actionWidth,
                      child: const Padding(
                        padding: EdgeInsets.all(6),
                        child: Center(child: Icon(Symbols.close, size: 18)),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
        if (stackTitle) SizedBox(height: 42, child: headingText),
        SizedBox(height: gap),
        Expanded(
          child: Padding(
            padding: EdgeInsets.symmetric(horizontal: side),
            child: HistoryEntrance(
              horizontal: true,
              key: ValueKey((home, mode, drill)),
              child: home
                  ? _categories(context, layout, height)
                  : showContent
                  ? Builder(builder: bodyBuilder!)
                  : SingleChildScrollView(
                      primary: false,
                      padding: EdgeInsets.fromLTRB(4, 4, 4, 16 + bottomInset),
                      child: HistoryRawStateBanner(
                        isEmpty: true,
                        emptyMessage: switch (mode) {
                          CosmosSidebarMode.nearby =>
                            s.historyNearbyUnavailable,
                          CosmosSidebarMode.routes =>
                            s.historyRoutesUnavailable,
                          CosmosSidebarMode.journeys =>
                            s.historyJourneysUnavailable,
                        },
                      ),
                    ),
            ),
          ),
        ),
      ],
    );
  }
}

class _Category extends StatefulWidget {
  const _Category({
    required this.item,
    required this.strip,
    required this.active,
    required this.onPressed,
    this.focusNode,
  });
  final CosmosSidebarMode item;
  final bool strip, active;
  final VoidCallback onPressed;
  final FocusNode? focusNode;

  @override
  State<_Category> createState() => _CategoryState();
}

class _CategoryState extends State<_Category> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final label = CosmosSidebar.modeTitle(context, widget.item);
    final strip = widget.strip;
    final icon = Icon(
      CosmosSidebar.modeIcon(widget.item),
      size: strip ? 20 : 24,
      color: widget.active || (!strip && _hover)
          ? m.accent
          : _hover
          ? m.ink
          : strip
          ? m.muted
          : m.secondary,
    );
    return HistoryAction(
      label: label,
      tooltip: strip ? label : null,
      selected: strip ? widget.active : null,
      focusNode: widget.focusNode,
      showHoverDecoration: false,
      onHover: (value) => setState(() => _hover = value),
      onPressed: widget.onPressed,
      child: strip
          ? Padding(
              padding: const EdgeInsets.all(6),
              child: Center(child: icon),
            )
          : Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              child: Row(
                children: [
                  icon,
                  const SizedBox(width: 16),
                  Expanded(
                    child: Text(
                      label,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: m.type(20, weight: FontWeight.w300, height: 1.3),
                    ),
                  ),
                ],
              ),
            ),
    );
  }
}

class _Grip extends StatefulWidget {
  const _Grip({
    required this.controller,
    required this.width,
    required this.offset,
  });
  final CosmosSidebarController controller;
  final double width, offset;
  @override
  State<_Grip> createState() => _GripState();
}

class _GripState extends State<_Grip> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    final resources = FluentTheme.of(context).resources;
    final open = widget.controller.isPanelOpen;
    final label = open ? s.historyClosePanel : s.historyCosmosViews;
    return HistoryAction(
      label: label,
      tooltip: label,
      expanded: open,
      pressure: false,
      showHoverDecoration: false,
      onHover: (value) => setState(() => _hover = value),
      onPressed: widget.controller.togglePanel,
      child: Stack(
        children: [
          Positioned(
            left: widget.offset,
            top: 0,
            bottom: 0,
            width: widget.width,
            child: ColoredBox(
              color: _hover
                  ? resources.subtleFillColorTertiary
                  : resources.subtleFillColorSecondary,
              child: Center(
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    spacing: 4,
                    children: List.generate(
                      3,
                      (_) => Container(
                        width: 4,
                        height: 4,
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          color: _hover ? m.ink : m.muted,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
