import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../utils/router/history.dart';
import '../../../utils/router/local_state_route_entry.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/router/navigation_history.dart';
import '../history_route_parameters.dart';
import 'history_raw_widgets.dart';

enum CosmosSidebarMode { nearby, routes, journeys }

/// Controls the 3-level Cosmos sidebar state machine and keeps transient panel
/// and detail states synchronized with a [NavigationHistory] via
/// [LocalStateRouteEntry].
class CosmosSidebarController extends ChangeNotifier {
  CosmosSidebarController({
    CosmosSidebarMode initialMode = CosmosSidebarMode.nearby,
    bool openInitially = false,
    NavigationHistory? history,
  }) : _mode = initialMode,
       _history = history ?? $history {
    if (openInitially) {
      openPanel(initialMode);
    }
  }

  final NavigationHistory _history;
  CosmosSidebarMode _mode;
  bool _isPanelOpen = false;
  String? _selectedItemId;
  LocalStateRouteEntry? _panelEntry;
  LocalStateRouteEntry? _detailEntry;
  bool _disposed = false;

  CosmosSidebarMode get mode => _mode;
  bool get isPanelOpen => _isPanelOpen;
  String? get selectedItemId => _selectedItemId;

  /// Current hierarchy level:
  /// - `0`: Panel closed (rail only)
  /// - `1`: Panel open (list / mode view)
  /// - `2`: Detail drill-down open (routes or journeys stops)
  int get level => !_isPanelOpen ? 0 : (_selectedItemId != null ? 2 : 1);

  void openPanel([CosmosSidebarMode? mode]) {
    if (_disposed) return;
    final targetMode = mode ?? _mode;
    final modeChanged = _mode != targetMode;
    _mode = targetMode;

    if (!_isPanelOpen) {
      _isPanelOpen = true;
      _selectedItemId = null;
      _pushPanelEntry();
      notifyListeners();
      return;
    }

    if (modeChanged && _selectedItemId != null) {
      _removeDetailEntry();
      _selectedItemId = null;
      notifyListeners();
    } else if (modeChanged) {
      notifyListeners();
    }
  }

  /// Selects a mode from the persistent left icon rail.
  ///
  /// - From Level 0: opens Level 1 in [targetMode] and pushes `cosmos:panel`.
  /// - Switching modes while Level 2 is open: closes Level 2 first and removes
  ///   `_detailEntry` from `$history` while keeping `_panelEntry` intact.
  /// - Clicking the already active mode while open collapses the panel cleanly.
  void selectMode(CosmosSidebarMode targetMode) {
    if (_disposed) return;

    if (!_isPanelOpen) {
      _mode = targetMode;
      _isPanelOpen = true;
      _selectedItemId = null;
      _pushPanelEntry();
      notifyListeners();
      return;
    }

    if (_mode == targetMode) {
      collapseAll();
      return;
    }

    if (_selectedItemId != null) {
      _removeDetailEntry();
      _selectedItemId = null;
    }
    _mode = targetMode;
    notifyListeners();
  }

  void togglePanel() {
    if (_disposed) return;
    if (_isPanelOpen) {
      collapseAll();
    } else {
      openPanel(_mode);
    }
  }

  /// Opens Level 2 detail drill-down for [itemId] (routes or journeys only).
  void openDetail(String itemId) {
    if (_disposed) return;
    if (_mode == CosmosSidebarMode.nearby) return;

    if (!_isPanelOpen) {
      _isPanelOpen = true;
      _pushPanelEntry();
    }

    if (_selectedItemId == itemId) return;

    final hadDetail = _selectedItemId != null;
    _selectedItemId = itemId;
    if (!hadDetail) {
      _pushDetailEntry();
    }
    notifyListeners();
  }

  /// Steps back one level via the router history, preserving strict LIFO
  /// ordering: Level 2 -> Level 1 -> Level 0.
  void stepBack() {
    if (_disposed || !_isPanelOpen) return;
    final expected = _detailEntry ?? _panelEntry;
    if (expected != null && identical(_history.current, expected)) {
      if (identical(_history, $history)) {
        $pop();
      } else {
        final (popped, entry) = _history.pop();
        if (popped && entry is LocalStateRouteEntry) {
          entry.onPop();
        }
      }
      return;
    }
    if (_selectedItemId != null) {
      _removeDetailEntry();
      _selectedItemId = null;
      notifyListeners();
      return;
    }
    _removePanelEntry();
    _isPanelOpen = false;
    notifyListeners();
  }

  /// Alias for [collapseAll] to close the sidebar completely.
  void close() => collapseAll();

  /// Collapses the sidebar back to Level 0 and removes both `_detailEntry` and
  /// `_panelEntry` from [_history].
  void collapseAll() {
    _removeDetailEntry();
    _removePanelEntry();

    if (_isPanelOpen || _selectedItemId != null) {
      _isPanelOpen = false;
      _selectedItemId = null;
      if (!_disposed) {
        notifyListeners();
      }
    }
  }

  void _pushPanelEntry() {
    if (_panelEntry != null) {
      if (_history.history.contains(_panelEntry)) return;
      _panelEntry = null;
    }
    final entry = LocalStateRouteEntry(
      id: 'cosmos:panel',
      ownerRoute: historyCosmosRoute,
      onPop: _onPanelPoppedFromRouter,
    );
    _panelEntry = entry;
    _history.pushLocalState(entry);
  }

  void _pushDetailEntry() {
    if (_detailEntry != null) {
      if (_history.history.contains(_detailEntry)) return;
      _detailEntry = null;
    }
    final entry = LocalStateRouteEntry(
      id: 'cosmos:detail',
      ownerRoute: historyCosmosRoute,
      onPop: _onDetailPoppedFromRouter,
    );
    _detailEntry = entry;
    _history.pushLocalState(entry);
  }

  void _removeDetailEntry() {
    final entry = _detailEntry;
    if (entry != null) {
      _detailEntry = null;
      _history.remove(entry);
    }
  }

  void _removePanelEntry() {
    final entry = _panelEntry;
    if (entry != null) {
      _panelEntry = null;
      _history.remove(entry);
    }
  }

  void _onDetailPoppedFromRouter() {
    _detailEntry = null;
    if (_disposed) return;
    if (_selectedItemId != null) {
      _selectedItemId = null;
      notifyListeners();
    }
  }

  void _onPanelPoppedFromRouter() {
    _panelEntry = null;
    _removeDetailEntry();
    if (_disposed) return;
    if (_isPanelOpen || _selectedItemId != null) {
      _isPanelOpen = false;
      _selectedItemId = null;
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _removeDetailEntry();
    _removePanelEntry();
    super.dispose();
  }
}

/// Persistent 72px left icon rail + expandable 3-level sidebar drawer for
/// Cosmos navigation.
class CosmosSidebar extends StatelessWidget {
  const CosmosSidebar({
    super.key,
    required this.controller,
    required this.maxAvailableWidth,
    this.focusTrackKey,
    this.focusFileId,
  });

  static const double railWidth = 72.0;
  static const double gripWidth = 28.0;
  static const double minPanelWidth = 120.0;
  static const double level1Width = 360.0;
  static const double level2Width = 520.0;

  final CosmosSidebarController controller;
  final double maxAvailableWidth;
  final String? focusTrackKey;
  final int? focusFileId;

  String _modeTitle(BuildContext context, CosmosSidebarMode mode) {
    final s = S.of(context);
    return switch (mode) {
      CosmosSidebarMode.nearby => s.historyNearby,
      CosmosSidebarMode.routes => s.historyRoutes,
      CosmosSidebarMode.journeys => s.historyJourneys,
    };
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final borderColor = theme.resources.dividerStrokeColorDefault;
    final surfaceColor = theme.micaBackgroundColor;
    final mediaPadding = MediaQuery.paddingOf(context);

    return AnimatedBuilder(
      animation: controller,
      builder: (context, _) {
        final isPanelOpen = controller.isPanelOpen;
        final isLevel2 = controller.level == 2;
        final desiredPanelWidth = isLevel2 ? level2Width : level1Width;
        final maxPanelBudget = math.max(
          0.0,
          maxAvailableWidth -
              railWidth -
              gripWidth -
              mediaPadding.right -
              8.0,
        );
        final canShowPanel = isPanelOpen && maxPanelBudget >= minPanelWidth;
        final effectivePanelWidth = math.min(desiredPanelWidth, maxPanelBudget);

        return Row(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Container(
              width: railWidth,
              padding: EdgeInsets.only(bottom: mediaPadding.bottom),
              decoration: BoxDecoration(
                color: surfaceColor,
                border: Border(
                  right: BorderSide(color: borderColor, width: 1.0),
                ),
              ),
              child: SingleChildScrollView(
                primary: false,
                child: Column(
                  children: [
                    const SizedBox(height: 12),
                    _RailButton(
                      icon: Symbols.explore,
                      label: s.historyNearby,
                      isActive:
                          isPanelOpen &&
                          controller.mode == CosmosSidebarMode.nearby,
                      onPressed: () =>
                          controller.selectMode(CosmosSidebarMode.nearby),
                    ),
                    const SizedBox(height: 8),
                    _RailButton(
                      icon: Symbols.route,
                      label: s.historyRoutes,
                      isActive:
                          isPanelOpen &&
                          controller.mode == CosmosSidebarMode.routes,
                      onPressed: () =>
                          controller.selectMode(CosmosSidebarMode.routes),
                    ),
                    const SizedBox(height: 8),
                    _RailButton(
                      icon: Symbols.timeline,
                      label: s.historyJourneys,
                      isActive:
                          isPanelOpen &&
                          controller.mode == CosmosSidebarMode.journeys,
                      onPressed: () =>
                          controller.selectMode(CosmosSidebarMode.journeys),
                    ),
                    const SizedBox(height: 12),
                  ],
                ),
              ),
            ),
            if (canShowPanel) ...[
              Container(
                width: effectivePanelWidth,
                decoration: BoxDecoration(
                  color: surfaceColor,
                  border: Border(
                    right: BorderSide(color: borderColor, width: 1.0),
                  ),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _buildPanelHeader(context, isLevel2),
                    Expanded(
                      child: _buildPanelBody(
                        context,
                        bottomInset: mediaPadding.bottom,
                      ),
                    ),
                  ],
                ),
              ),
              _CollapseGrip(
                borderColor: borderColor,
                surfaceColor: surfaceColor,
                bottomInset: mediaPadding.bottom,
                tooltip: s.historyCollapseSidebar,
                onPressed: controller.collapseAll,
              ),
            ],
          ],
        );
      },
    );
  }

  Widget _buildPanelHeader(BuildContext context, bool isLevel2) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final modeTitle = _modeTitle(context, controller.mode);

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
      decoration: BoxDecoration(
        border: Border(
          bottom: BorderSide(
            color: theme.resources.dividerStrokeColorDefault,
            width: 1.0,
          ),
        ),
      ),
      child: Row(
        children: [
          Tooltip(
            message: isLevel2
                ? s.historyBackToMode(modeTitle)
                : s.historyClosePanel,
            child: IconButton(
              icon: Transform.flip(
                flipX:
                    Directionality.of(context) == TextDirection.rtl &&
                    !Symbols.arrow_back.matchTextDirection,
                child: const Icon(Symbols.arrow_back, size: 16),
              ),
              onPressed: controller.stepBack,
            ),
          ),
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              modeTitle,
              style: theme.typography.bodyStrong,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildPanelBody(
    BuildContext context, {
    required double bottomInset,
  }) {
    final s = S.of(context);
    final typography = FluentTheme.of(context).typography;
    final secondaryColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;
    final mode = controller.mode;

    final unavailableMessage = switch (mode) {
      CosmosSidebarMode.nearby => s.historyNearbyUnavailable,
      CosmosSidebarMode.routes => s.historyRoutesUnavailable,
      CosmosSidebarMode.journeys => s.historyJourneysUnavailable,
    };

    return SingleChildScrollView(
      padding: EdgeInsets.fromLTRB(12, 12, 12, 12 + bottomInset),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (mode == CosmosSidebarMode.nearby &&
              ((focusTrackKey != null && focusTrackKey!.isNotEmpty) ||
                  focusFileId != null)) ...[
            Text(
              'Focused anchor: ${focusTrackKey != null && focusTrackKey!.isNotEmpty ? focusTrackKey! : 'File #$focusFileId'}',
              style: typography.caption?.copyWith(color: secondaryColor),
            ),
            const SizedBox(height: 8),
          ],
          HistoryRawStateBanner(
            isEmpty: true,
            emptyMessage: unavailableMessage,
          ),
        ],
      ),
    );
  }
}

class _RailButton extends StatelessWidget {
  const _RailButton({
    required this.icon,
    required this.label,
    required this.isActive,
    required this.onPressed,
  });

  final IconData icon;
  final String label;
  final bool isActive;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final activeColor = theme.accentColor;

    return Semantics(
      button: true,
      selected: isActive,
      label: label,
      onTap: onPressed,
      excludeSemantics: true,
      child: Tooltip(
        message: label,
        child: SizedBox(
          width: 60,
          child: Button(
            onPressed: onPressed,
            style: ButtonStyle(
              padding: WidgetStateProperty.all(
                const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
              ),
              backgroundColor: isActive
                  ? WidgetStateProperty.all(activeColor.withValues(alpha: 0.16))
                  : null,
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(icon, size: 20, color: isActive ? activeColor : null),
                const SizedBox(height: 4),
                Text(
                  label,
                  style: theme.typography.caption?.copyWith(
                    color: isActive ? activeColor : null,
                  ),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _CollapseGrip extends StatelessWidget {
  const _CollapseGrip({
    required this.borderColor,
    required this.surfaceColor,
    required this.bottomInset,
    required this.tooltip,
    required this.onPressed,
  });

  final Color borderColor;
  final Color surfaceColor;
  final double bottomInset;
  final String tooltip;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: CosmosSidebar.gripWidth,
      padding: EdgeInsets.only(bottom: bottomInset),
      decoration: BoxDecoration(
        color: surfaceColor,
        border: Border(
          right: BorderSide(color: borderColor, width: 1.0),
        ),
      ),
      alignment: Alignment.center,
      child: Tooltip(
        message: tooltip,
        child: IconButton(
          icon: Transform.flip(
            flipX:
                Directionality.of(context) == TextDirection.rtl &&
                !Symbols.chevron_left.matchTextDirection,
            child: const Icon(Symbols.chevron_left, size: 16),
          ),
          onPressed: onPressed,
        ),
      ),
    );
  }
}
