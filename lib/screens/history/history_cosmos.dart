import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/history_scope.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/router_path.dart';
import '../../utils/api/history/history_api.dart';
import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import 'history_route_parameters.dart';
import 'widgets/cosmos_sidebar.dart';
import 'widgets/history_raw_widgets.dart';

const int _cosmosLensCount = 4;

class HistoryCosmosPage extends StatefulWidget {
  const HistoryCosmosPage({super.key});

  @override
  State<HistoryCosmosPage> createState() => _HistoryCosmosPageState();
}

class _HistoryCosmosPageState extends State<HistoryCosmosPage> {
  late final CosmosSidebarController _sidebarController;
  late final FocusNode _keyboardFocusNode;
  HistoryCosmosParameter? _parameter;
  bool _hasInitializedRoute = false;

  int? _activeLibraryGeneration;
  bool _isAvailable = true;
  bool _hasLoadedOnce = false;
  int _activeLensIndex = 0;
  int _requestGeneration = 0;

  HistoryDiagnosticsResponse? _diagnostics;
  bool _isLoading = true;
  Object? _error;

  @override
  void initState() {
    super.initState();
    _sidebarController = CosmosSidebarController();
    _keyboardFocusNode = FocusNode(debugLabel: 'HistoryCosmosPage');
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_hasInitializedRoute) {
      _hasInitializedRoute = true;
      final rawArgs =
          ModalRoute.of(context)?.settings.arguments ?? $router.parameter;
      _parameter = extractHistoryRouteParameter<HistoryCosmosParameter>(
        rawArgs,
      );
      final initialMode = _parseInitialMode(_parameter?.initialMode);
      if (initialMode != null) {
        _sidebarController.openPanel(initialMode);
      }
    }

    final scopeProvider = context.watch<HistoryScopeProvider>();
    final available = libraryRequestAvailable(
      context,
      (p) => p.historyDiagnosticsRequest,
      listen: true,
    );
    final libraryChanged =
        _activeLibraryGeneration != scopeProvider.libraryGeneration;
    final availabilityChanged = _isAvailable != available;

    if (!_hasLoadedOnce || libraryChanged || availabilityChanged) {
      _hasLoadedOnce = true;
      _activeLibraryGeneration = scopeProvider.libraryGeneration;
      _isAvailable = available;

      if (!available) {
        _requestGeneration++;
        _diagnostics = null;
        _isLoading = false;
        _error = null;
      } else {
        unawaited(_loadDiagnostics());
      }
    }
  }

  CosmosSidebarMode? _parseInitialMode(String? rawMode) {
    if (rawMode == null) return null;
    return switch (rawMode.toLowerCase()) {
      'nearby' => CosmosSidebarMode.nearby,
      'routes' => CosmosSidebarMode.routes,
      'journeys' => CosmosSidebarMode.journeys,
      _ => null,
    };
  }

  Future<void> _loadDiagnostics() async {
    final generation = ++_requestGeneration;
    setState(() {
      _diagnostics = null;
      _isLoading = true;
      _error = null;
    });

    try {
      final response = await fetchHistoryDiagnostics();
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _diagnostics = response;
        _isLoading = false;
        _error = null;
      });
    } catch (error) {
      if (!mounted || generation != _requestGeneration) return;
      setState(() {
        _diagnostics = null;
        _isLoading = false;
        _error = error;
      });
    }
  }

  void _selectLens(int index) {
    if (index < 0 || index >= _cosmosLensCount) return;
    if (_activeLensIndex == index) return;
    setState(() {
      _activeLensIndex = index;
    });
  }

  KeyEventResult _handleKeyEvent(FocusNode node, KeyEvent event) {
    if (event is! KeyDownEvent) return KeyEventResult.ignored;

    final primaryContext = FocusManager.instance.primaryFocus?.context;
    if (primaryContext != null &&
        (primaryContext.widget is EditableText ||
            primaryContext.findAncestorWidgetOfExactType<EditableText>() !=
                null)) {
      return KeyEventResult.ignored;
    }

    final hardware = HardwareKeyboard.instance;
    if (hardware.isControlPressed ||
        hardware.isMetaPressed ||
        hardware.isAltPressed ||
        hardware.isShiftPressed) {
      return KeyEventResult.ignored;
    }

    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.keyI) {
      _sidebarController.togglePanel();
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.digit1) {
      _selectLens(0);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.digit2) {
      _selectLens(1);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.digit3) {
      _selectLens(2);
      return KeyEventResult.handled;
    }
    if (key == LogicalKeyboardKey.digit4) {
      _selectLens(3);
      return KeyEventResult.handled;
    }

    // Never swallow Escape or Backspace; let global navigation handle them.
    return KeyEventResult.ignored;
  }

  @override
  void dispose() {
    _sidebarController.dispose();
    _keyboardFocusNode.dispose();
    super.dispose();
  }

  Widget _buildMainStage(
    BuildContext context, {
    double horizontalPadding = 20.0,
  }) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final mediaPadding = MediaQuery.paddingOf(context);
    final diagnostics = _diagnostics;
    final param = _parameter;
    final lensNames = <String>[
      s.historyLensSemantic,
      s.historyLensInstruments,
      s.historyLensMood,
      s.historyLensTimeOfDay,
    ];
    final hasFocusParam =
        param != null &&
        (param.focusFileId != null ||
            (param.focusTrackKey != null && param.focusTrackKey!.isNotEmpty) ||
            (param.focusDate != null && param.focusDate!.isNotEmpty));

    return SingleChildScrollView(
      padding: EdgeInsets.fromLTRB(
        horizontalPadding,
        20,
        horizontalPadding + mediaPadding.right,
        20 + mediaPadding.bottom,
      ),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 640),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(s.historyCosmos, style: typography.subtitle),
            const SizedBox(height: 12),
            Text('Lens', style: typography.bodyStrong),
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (int i = 0; i < lensNames.length; i++)
                  _activeLensIndex == i
                      ? FilledButton(
                          onPressed: () => _selectLens(i),
                          child: Text('${i + 1}. ${lensNames[i]}'),
                        )
                      : Button(
                          onPressed: () => _selectLens(i),
                          child: Text('${i + 1}. ${lensNames[i]}'),
                        ),
              ],
            ),
            const SizedBox(height: 20),
            Text('Diagnostics', style: typography.bodyStrong),
            const SizedBox(height: 8),
            if (!_isAvailable)
              const HistoryRawStateBanner(isUnavailable: true)
            else if (_isLoading)
              const HistoryRawStateBanner(isLoading: true)
            else if (_error != null)
              HistoryRawStateBanner(error: _error, onRetry: _loadDiagnostics)
            else if (diagnostics == null)
              const HistoryRawStateBanner(
                isEmpty: true,
                emptyMessage: 'No Cosmos diagnostics available',
              )
            else ...[
              HistoryRawMetricRow(
                label: 'Cosmos indexed tracks',
                value: '${diagnostics.cosmosIndexedTracks}',
              ),
              HistoryRawMetricRow(
                label: 'Total events',
                value: '${diagnostics.totalEvents}',
              ),
              HistoryRawMetricRow(
                label: 'Total sessions',
                value: '${diagnostics.totalSessions}',
              ),
              HistoryRawMetricRow(
                label: 'Earliest date',
                value: diagnostics.earliestDate ?? '\u2014',
              ),
              HistoryRawMetricRow(
                label: 'Latest date',
                value: diagnostics.latestDate ?? '\u2014',
              ),
            ],
            if (hasFocusParam) ...[
              const SizedBox(height: 20),
              Text('Focused target', style: typography.bodyStrong),
              const SizedBox(height: 8),
              if (param.focusFileId != null)
                HistoryRawMetricRow(
                  label: 'File ID',
                  value: '${param.focusFileId}',
                ),
              if (param.focusTrackKey != null &&
                  param.focusTrackKey!.isNotEmpty)
                HistoryRawMetricRow(
                  label: 'Track key',
                  value: param.focusTrackKey!,
                ),
              if (param.focusDate != null && param.focusDate!.isNotEmpty)
                HistoryRawMetricRow(
                  label: 'Focus date',
                  value: param.focusDate!,
                ),
              if (param.focusTrackKey != null &&
                  param.focusTrackKey!.isNotEmpty) ...[
                const SizedBox(height: 8),
                HistoryRawInteractiveRow(
                  title: s.historyOpenTrackDetails,
                  subtitle: param.focusTrackKey!,
                  onTap: () => $push(
                    historyEntityRoute,
                    arguments: HistoryEntityParameter(
                      kind: HistoryEntityKindSignal.track,
                      key: param.focusTrackKey!,
                      displayName: param.focusTrackKey!,
                    ),
                  ),
                ),
              ],
            ],
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return PageContentFrame(
      builder: (context) {
        return Focus(
          focusNode: _keyboardFocusNode,
          autofocus: true,
          onKeyEvent: _handleKeyEvent,
          child: LayoutBuilder(
            builder: (context, constraints) {
              final maxWidth = constraints.maxWidth.isFinite
                  ? constraints.maxWidth
                  : 1024.0;
              final isCompactViewport = maxWidth < 720.0;
              final canShowMainStage =
                  maxWidth >= CosmosSidebar.railWidth + 120.0;
              final stageHorizontalPadding = maxWidth < 200.0 ? 8.0 : 20.0;

              if (isCompactViewport) {
                return Stack(
                  children: [
                    if (canShowMainStage)
                      Positioned.fill(
                        left: CosmosSidebar.railWidth,
                        child: AnimatedBuilder(
                          animation: _sidebarController,
                          builder: (context, child) {
                            final isPanelOpen = _sidebarController.isPanelOpen;
                            return ExcludeFocus(
                              excluding: isPanelOpen,
                              child: ExcludeSemantics(
                                excluding: isPanelOpen,
                                child: child!,
                              ),
                            );
                          },
                          child: _buildMainStage(
                            context,
                            horizontalPadding: stageHorizontalPadding,
                          ),
                        ),
                      ),
                    if (canShowMainStage)
                      AnimatedBuilder(
                        animation: _sidebarController,
                        builder: (context, _) {
                          if (!_sidebarController.isPanelOpen) {
                            return const SizedBox.shrink();
                          }
                          return Positioned.fill(
                            left: CosmosSidebar.railWidth,
                            child: Semantics(
                              button: true,
                              label: s.historyClosePanel,
                              onTap: _sidebarController.collapseAll,
                              child: GestureDetector(
                                behavior: HitTestBehavior.opaque,
                                onTap: _sidebarController.collapseAll,
                                child: ColoredBox(
                                  color: Colors.black.withValues(alpha: 0.35),
                                ),
                              ),
                            ),
                          );
                        },
                      ),
                    Positioned(
                      top: 0,
                      bottom: 0,
                      left: 0,
                      child: CosmosSidebar(
                        controller: _sidebarController,
                        maxAvailableWidth: maxWidth,
                        focusTrackKey: _parameter?.focusTrackKey,
                        focusFileId: _parameter?.focusFileId,
                      ),
                    ),
                  ],
                );
              }

              return Row(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  CosmosSidebar(
                    controller: _sidebarController,
                    maxAvailableWidth: math.max(
                      CosmosSidebar.railWidth,
                      maxWidth - 280.0,
                    ),
                    focusTrackKey: _parameter?.focusTrackKey,
                    focusFileId: _parameter?.focusFileId,
                  ),
                  Expanded(
                    child: _buildMainStage(
                      context,
                      horizontalPadding: stageHorizontalPadding,
                    ),
                  ),
                ],
              );
            },
          ),
        );
      },
    );
  }
}
