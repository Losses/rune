import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart' show OverflowBoxFit;
import 'package:provider/provider.dart';

import '../../config/route_paths.dart';
import '../../providers/history_scope.dart';
import '../../providers/responsive_providers.dart';
import '../../screens/history/widgets/history_interaction.dart';
import '../../screens/history/widgets/history_metro.dart';
import '../../utils/dialogs/show_history_period_dialog.dart';
import '../../utils/history/history_layout.dart';
import '../../utils/kept_clear.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../smooth_horizontal_scroll.dart';
import 'page_chrome.dart';

/// Two levels of pivots. Switching peers replaces the selected pane, while
/// opening a report preserves the overview beneath it for a return trip.
class HistoryNavigation extends StatelessWidget {
  const HistoryNavigation({
    super.key,
    required this.path,
    this.searchButton,
    this.controlsWidth = 0,
  });

  final String path;

  /// The shell's search action, when it is not already in the window frame.
  final Widget? searchButton;

  /// Native window buttons occupy physical left space even in RTL.
  final double controlsWidth;

  void _overview() {
    if (path == historyRoute) return;
    if (!$popTo(historyRoute)) $replace(historyRoute);
  }

  void _select(String route) {
    if (path == route) return;
    if (route == historyRoute) {
      _overview();
    } else if (path == historyRoute) {
      $push(route);
    } else {
      $replace(route);
    }
  }

  @override
  Widget build(BuildContext context) {
    final pane = path == historyCosmosRoute
        ? context.watch<HistoryScopeProvider?>()?.cosmosPane
        : null;
    if (pane == null) return _header(context, 0);
    return ValueListenableBuilder(
      valueListenable: pane,
      builder: (context, value, _) {
        if (value?.overlay == true) return const SizedBox.shrink();
        return _header(context, value?.right ?? 0);
      },
    );
  }

  Widget _header(BuildContext context, double right) {
    final s = S.of(context);
    final safe = context.keptClear;
    final chrome = pageChromeOf(context);
    final responsive = context.watch<ResponsiveProvider>();
    final scope =
        isHistoryPeriodScopedRoute(path) && !historyPeriodInPage(responsive)
        ? context.watch<HistoryScopeProvider?>()?.scope
        : null;
    final deep = path != historyRoute && isHistoryPeriodScopedRoute(path);
    final links = deep
        ? [
            (historyActivityRoute, s.historyActivity),
            (historyTopChartsRoute, s.historyTopCharts),
            (historyCalendarRoute, s.historyCalendar),
            (historyClockRoute, s.historyClock),
            (historyTasteRoute, s.historyTaste),
            (historyHabitsRoute, s.historyHabits),
          ]
        : [
            (historyRoute, s.historyOverview),
            (historyCosmosRoute, s.historyCosmos),
            (historyTimelineRoute, s.historyTimeline),
          ];
    final heading = deep ? s.historyOverview : s.history;
    final width = math.max(
      0.0,
      MediaQuery.sizeOf(context).width - safe.horizontal - right,
    );
    final edge = width >= 650
        ? 40.0
        : width >= 360
        ? 20.0
        : width >= 200
        ? 12.0
        : 4.0;
    // At high interface scales, spend the last few pixels on keeping
    // all three short pivots visible. Never shrink their touch targets.
    final spacing = width < 200
        ? 2.0
        : width < 268
        ? 6.0
        : width < 380
        ? 16.0
        : 24.0;
    final scale = MediaQuery.textScalerOf(context).scale(17) / 17;
    final rowHeight = math.max(48.0, 24 + 24 * scale);
    final titleHeight = math.max(0.0, chrome.header - rowHeight);
    final full = width >= 650 && scale <= 1.15 && titleHeight >= 56;
    final reduced =
        MediaQuery.disableAnimationsOf(context) ||
        MediaQuery.accessibleNavigationOf(context);
    // Keep the period and pivots at full width. Only the title shares a
    // row with search, and both move out of the way of the Cosmos drawer.
    final header = Align(
      alignment: Alignment.topCenter,
      child: Padding(
        padding: EdgeInsets.fromLTRB(
          safe.left + math.max(edge, controlsWidth + 4),
          safe.top,
          safe.right + edge + right,
          0,
        ),
        child: SizedBox(
          height: chrome.header,
          child: FocusTraversalGroup(
            policy: WidgetOrderTraversalPolicy(),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: EdgeInsets.only(
                    right: searchButton == null ? 0 : math.max(0, 68 - edge),
                  ),
                  child: SizedBox(
                    height: titleHeight,
                    child: AnimatedSwitcher(
                      layoutBuilder: (current, previous) => Stack(
                        alignment: AlignmentDirectional.topStart,
                        children: [...previous, ?current],
                      ),
                      duration: reduced
                          ? Duration.zero
                          : const Duration(milliseconds: 300),
                      switchInCurve: HistoryMetro.ease,
                      transitionBuilder: (child, value) => FadeTransition(
                        opacity: value,
                        child: SlideTransition(
                          position: Tween(
                            begin: const Offset(.11, 0),
                            end: Offset.zero,
                          ).animate(value),
                          child: child,
                        ),
                      ),
                      child: _Pivot(
                        key: ValueKey(heading),
                        text: heading,
                        title: true,
                        cropped: full,
                        hint: path == historyRoute
                            ? s.library
                            : s.historyOverview,
                        activate: path == historyRoute
                            ? () {
                                if (!$popTo('/library')) $replace('/library');
                              }
                            : _overview,
                      ),
                    ),
                  ),
                ),
                Expanded(
                  child: Row(
                    children: [
                      Expanded(
                        child: SmoothHorizontalScroll(
                          builder: (context, controller) =>
                              SingleChildScrollView(
                                controller: controller,
                                scrollDirection: Axis.horizontal,
                                child: Row(
                                  spacing: spacing,
                                  children: [
                                    for (final (index, (route, label))
                                        in links.indexed)
                                      HistoryEntrance(
                                        key: ValueKey(route),
                                        index: index,
                                        horizontal: true,
                                        child: _Pivot(
                                          text: label,
                                          selected: path == route,
                                          activate: () => _select(route),
                                        ),
                                      ),
                                  ],
                                ),
                              ),
                        ),
                      ),
                      if (scope != null)
                        ConstrainedBox(
                          constraints: BoxConstraints(maxWidth: width * .35),
                          child: Padding(
                            padding: const EdgeInsetsDirectional.only(
                              start: 12,
                            ),
                            child: _Pivot(
                              text: formatHistoryPeriodScope(context, scope),
                              hint: s.historyOpenPeriod,
                              activate: () => showHistoryPeriodDialog(context),
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
    if (searchButton == null) return header;
    return Stack(
      children: [
        header,
        Positioned(
          top: safe.top + (titleHeight - 48).clamp(0.0, 12.0),
          right: safe.right + right + 12,
          width: 48,
          height: 48,
          child: searchButton!,
        ),
      ],
    );
  }
}

class _Pivot extends StatefulWidget {
  const _Pivot({
    super.key,
    required this.text,
    required this.activate,
    this.title = false,
    this.cropped = false,
    this.selected,
    this.hint,
  });
  final String text;
  final VoidCallback activate;
  final bool title, cropped;
  final bool? selected;
  final String? hint;

  @override
  State<_Pivot> createState() => _PivotState();
}

class _PivotState extends State<_Pivot> {
  bool _hover = false;
  bool _focused = false;

  void _reveal() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || widget.title || widget.selected == null) return;
      final viewport = Scrollable.maybeOf(context, axis: Axis.horizontal);
      final target = context.findRenderObject();
      if (target != null &&
          viewport != null &&
          viewport.position.hasContentDimensions) {
        viewport.position.ensureVisible(target, alignment: .5);
      }
    });
  }

  @override
  void initState() {
    super.initState();
    if (widget.selected == true) _reveal();
  }

  @override
  void didUpdateWidget(_Pivot oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.selected == true && oldWidget.selected != true) _reveal();
  }

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final large = widget.title;
    final color = _focused || widget.selected == true
        ? m.ink
        : _hover || m.highContrast
        ? m.secondary
        : large
        ? m.ink.withValues(alpha: m.dark ? .38 : .47)
        : m.muted;
    final text = Text(
      widget.text.toLowerCase(),
      maxLines: 1,
      softWrap: false,
      overflow: TextOverflow.ellipsis,
      style: m
          .type(
            large ? (widget.cropped ? 86 : 52) : 17,
            weight: large ? FontWeight.w300 : FontWeight.w400,
            color: color,
            height: large ? .9 : 1.28,
            tracking: large ? -.03 : 0,
          )
          .copyWith(
            decoration: m.highContrast && widget.selected == true
                ? TextDecoration.underline
                : TextDecoration.none,
            decorationColor: color,
          ),
    );
    return HistoryAction(
      label: widget.text,
      tooltip: widget.hint,
      hint: widget.hint,
      selected: widget.selected,
      header: widget.title,
      showHoverDecoration: false,
      pressure: false,
      onPressed: widget.activate,
      onHover: (v) => setState(() => _hover = v),
      onFocusChange: (v) {
        setState(() => _focused = v);
        if (v) _reveal();
      },
      child: large
          ? widget.cropped
                ? ClipRect(
                    child: OverflowBox(
                      alignment: AlignmentDirectional.topStart,
                      maxHeight: double.infinity,
                      fit: OverflowBoxFit.deferToChild,
                      child: Transform.translate(
                        offset: const Offset(0, -30),
                        child: text,
                      ),
                    ),
                  )
                : FittedBox(
                    fit: BoxFit.scaleDown,
                    alignment: AlignmentDirectional.centerStart,
                    child: text,
                  )
          : Padding(
              padding: const EdgeInsets.only(top: 3),
              child: Center(widthFactor: 1, child: text),
            ),
    );
  }
}
