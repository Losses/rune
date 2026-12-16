import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/history_scope.dart';
import '../../../providers/responsive_providers.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/show_history_period_dialog.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/router_transition_parameter.dart';
import '../../../widgets/navigation_bar/page_content_frame.dart';
import '../../../widgets/smooth_horizontal_scroll.dart';

/// Layout metrics provided by [HistoryStageScrollView] to descendant History
/// panes and sections.
class HistoryStageLayoutScope extends InheritedWidget {
  const HistoryStageLayoutScope({
    super.key,
    required this.isHorizontal,
    required this.paneWidth,
    required this.availableHeight,
    required super.child,
  });

  final bool isHorizontal;
  final double paneWidth;
  final double availableHeight;

  static HistoryStageLayoutScope? maybeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<HistoryStageLayoutScope>();
  }

  static HistoryStageLayoutScope of(BuildContext context) {
    final scope = maybeOf(context);
    assert(scope != null, 'No HistoryStageLayoutScope found in context');
    return scope!;
  }

  @override
  bool updateShouldNotify(HistoryStageLayoutScope oldWidget) {
    return isHorizontal != oldWidget.isHorizontal ||
        paneWidth != oldWidget.paneWidth ||
        availableHeight != oldWidget.availableHeight;
  }
}

/// Adaptive stage scroll container for History screens.
///
/// Renders a horizontal [SmoothHorizontalScroll] stage on [DeviceType.tv]
/// (desktop/tablet) and a vertical [SingleChildScrollView] on narrow
/// breakpoints (`zune`, `dock`, `belt`, `band`). On narrow breakpoints, when
/// [showCompactPeriodButton] is enabled, a compact period-scope button is
/// displayed at the top so the period selector stays reachable.
class HistoryStageScrollView extends StatelessWidget {
  const HistoryStageScrollView({
    super.key,
    this.children,
    this.builder,
    this.showCompactPeriodButton = true,
    this.padding,
    this.controller,
  }) : assert(
         (children == null) != (builder == null),
         'Provide either children or builder.',
       );

  final List<Widget>? children;
  final List<Widget> Function(BuildContext context, bool isHorizontal)? builder;
  final bool showCompactPeriodButton;
  final EdgeInsets? padding;
  final SmoothScrollController? controller;

  @override
  Widget build(BuildContext context) {
    return PageContentFrame(
      builder: (context) {
        return DeviceTypeBuilder(
          deviceType: const [
            DeviceType.band,
            DeviceType.belt,
            DeviceType.dock,
            DeviceType.zune,
            DeviceType.tv,
          ],
          builder: (context, activeBreakpoint) {
            final isHorizontal = activeBreakpoint == DeviceType.tv;
            final basePadding = getScrollContainerPadding(context);
            final effectivePadding =
                padding ??
                (isHorizontal
                    ? EdgeInsets.only(
                        left: basePadding.left,
                        top: basePadding.top + 16.0,
                        right: basePadding.right + 32.0,
                        bottom: basePadding.bottom + 32.0,
                      )
                    : EdgeInsets.only(
                        left: basePadding.left + 12.0,
                        top: basePadding.top + 12.0,
                        right: basePadding.right + 12.0,
                        bottom: basePadding.bottom + 32.0,
                      ));

            return LayoutBuilder(
              builder: (context, constraints) {
                final double paneWidth = isHorizontal
                    ? 340.0
                    : double.infinity;
                final double availableHeight =
                    isHorizontal && constraints.maxHeight.isFinite
                    ? math.max(
                        0.0,
                        constraints.maxHeight - effectivePadding.vertical,
                      )
                    : double.infinity;

                return HistoryStageLayoutScope(
                  isHorizontal: isHorizontal,
                  paneWidth: paneWidth,
                  availableHeight: availableHeight,
                  child: Builder(
                    builder: (innerContext) {
                      final items =
                          children ?? builder!(innerContext, isHorizontal);

                      if (isHorizontal) {
                        return SmoothHorizontalScroll(
                          controller: controller,
                          builder: (context, scrollController) =>
                              SingleChildScrollView(
                                scrollDirection: Axis.horizontal,
                                controller: scrollController,
                                padding: effectivePadding,
                                child: Row(
                                  crossAxisAlignment: CrossAxisAlignment.start,
                                  children: items,
                                ),
                              ),
                        );
                      }

                      return SingleChildScrollView(
                        padding: effectivePadding,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            if (showCompactPeriodButton)
                              const _CompactHistoryPeriodBar(),
                            ...items,
                          ],
                        ),
                      );
                    },
                  ),
                );
              },
            );
          },
        );
      },
    );
  }
}

class _CompactHistoryPeriodBar extends StatelessWidget {
  const _CompactHistoryPeriodBar();

  @override
  Widget build(BuildContext context) {
    final scopeProvider = context.watch<HistoryScopeProvider?>();
    if (scopeProvider == null) return const SizedBox.shrink();
    final s = S.of(context);
    final label = formatHistoryPeriodScope(context, scopeProvider.scope);

    return Padding(
      padding: const EdgeInsets.only(bottom: 12.0),
      child: Align(
        alignment: AlignmentDirectional.centerStart,
        child: Tooltip(
          message: s.historyPeriodScope,
          child: Button(
            onPressed: () => showHistoryPeriodDialog(context),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Icon(Symbols.calendar_month, size: 16),
                const SizedBox(width: 8),
                Flexible(
                  child: Text(
                    label,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Constrained-width column for raw History metrics and lists inside a section
/// container.
///
/// Uses `width: 340` by default on horizontal desktop stages (with internal
/// vertical scrolling when bounded by viewport height) and `double.infinity`
/// on narrow vertical layouts.
class HistoryRawPane extends StatelessWidget {
  const HistoryRawPane({
    super.key,
    required this.children,
    this.width,
    this.padding,
    this.spacing = 8.0,
  });

  final List<Widget> children;
  final double? width;
  final EdgeInsetsGeometry? padding;
  final double spacing;

  @override
  Widget build(BuildContext context) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final isHorizontal = layout?.isHorizontal ?? false;
    final resolvedWidth = width ?? (isHorizontal ? 340.0 : double.infinity);

    final spacedChildren = <Widget>[];
    for (int i = 0; i < children.length; i++) {
      if (i > 0 && spacing > 0) {
        spacedChildren.add(SizedBox(height: spacing));
      }
      spacedChildren.add(children[i]);
    }

    Widget content = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: spacedChildren,
    );

    if (padding != null) {
      content = Padding(padding: padding!, child: content);
    }

    if (isHorizontal) {
      return SizedBox(
        width: resolvedWidth,
        child: LayoutBuilder(
          builder: (context, constraints) {
            final fallbackHeight = layout?.availableHeight ?? double.infinity;
            final maxPaneHeight = constraints.maxHeight.isFinite
                ? constraints.maxHeight
                : fallbackHeight;
            if (maxPaneHeight.isFinite) {
              return ConstrainedBox(
                constraints: BoxConstraints(
                  maxHeight: math.max(0.0, maxPaneHeight),
                ),
                child: SingleChildScrollView(
                  primary: false,
                  padding: EdgeInsets.only(right: desktopScrollbarGutterFor()),
                  child: content,
                ),
              );
            }
            return content;
          },
        ),
      );
    }

    return SizedBox(width: resolvedWidth, child: content);
  }
}

/// Clean key-value metric row styled with the active Fluent typography.
class HistoryRawMetricRow extends StatelessWidget {
  const HistoryRawMetricRow({
    super.key,
    required this.label,
    required this.value,
    this.detail,
  });

  final String label;
  final String value;
  final String? detail;

  @override
  Widget build(BuildContext context) {
    final typography = FluentTheme.of(context).typography;
    final captionColor = FluentTheme.of(context).resources.textFillColorSecondary;

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 2.0),
      child: LayoutBuilder(
        builder: (context, constraints) {
          if (constraints.maxWidth < 140.0) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  label,
                  style: typography.body?.copyWith(color: captionColor),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                Text(
                  value,
                  style: typography.bodyStrong,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                if (detail != null && detail!.isNotEmpty)
                  Text(
                    detail!,
                    style: typography.caption?.copyWith(color: captionColor),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
              ],
            );
          }

          return Row(
            crossAxisAlignment: CrossAxisAlignment.baseline,
            textBaseline: TextBaseline.alphabetic,
            children: [
              Expanded(
                child: Text(
                  label,
                  style: typography.body?.copyWith(color: captionColor),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              const SizedBox(width: 12),
              Flexible(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      value,
                      style: typography.bodyStrong,
                      textAlign: TextAlign.end,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                    if (detail != null && detail!.isNotEmpty)
                      Text(
                        detail!,
                        style: typography.caption?.copyWith(
                          color: captionColor,
                        ),
                        textAlign: TextAlign.end,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                  ],
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// Interactive row for drilling down into History entities, dates, hours, or
/// deep pages.
class HistoryRawInteractiveRow extends StatelessWidget {
  const HistoryRawInteractiveRow({
    super.key,
    required this.title,
    this.subtitle,
    this.trailing,
    this.isSelected = false,
    this.onTap,
  });

  final String title;
  final String? subtitle;
  final String? trailing;
  final bool isSelected;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final secondaryColor = theme.resources.textFillColorSecondary;

    return LayoutBuilder(
      builder: (context, constraints) {
        final isCompact = constraints.maxWidth < 140.0;
        final horizontalPadding = isCompact ? 4.0 : 10.0;

        final Widget rowContent;
        if (isCompact) {
          rowContent = Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              Text(
                title,
                style: typography.bodyStrong,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
              if (subtitle != null && subtitle!.isNotEmpty) ...[
                const SizedBox(height: 2),
                Text(
                  subtitle!,
                  style: typography.caption?.copyWith(color: secondaryColor),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
              if (trailing != null && trailing!.isNotEmpty) ...[
                const SizedBox(height: 2),
                Text(
                  trailing!,
                  style: typography.caption?.copyWith(color: secondaryColor),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ],
            ],
          );
        } else {
          rowContent = Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      title,
                      style: typography.bodyStrong,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                    if (subtitle != null && subtitle!.isNotEmpty) ...[
                      const SizedBox(height: 2),
                      Text(
                        subtitle!,
                        style: typography.caption?.copyWith(
                          color: secondaryColor,
                        ),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ],
                  ],
                ),
              ),
              if (trailing != null && trailing!.isNotEmpty) ...[
                const SizedBox(width: 12),
                Flexible(
                  child: Text(
                    trailing!,
                    style: typography.caption?.copyWith(color: secondaryColor),
                    textAlign: TextAlign.end,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            ],
          );
        }

        if (onTap == null) {
          return Semantics(
            selected: isSelected,
            child: Padding(
              padding: EdgeInsets.symmetric(
                horizontal: horizontalPadding,
                vertical: 8,
              ),
              child: rowContent,
            ),
          );
        }

        return Semantics(
          selected: isSelected,
          child: Button(
            onPressed: onTap,
            style: ButtonStyle(
              padding: WidgetStateProperty.all(
                EdgeInsets.symmetric(
                  horizontal: horizontalPadding,
                  vertical: 8,
                ),
              ),
            ),
            child: rowContent,
          ),
        );
      },
    );
  }
}

/// Displays loading, unavailable, error (with optional retry), or empty state
/// inline without using InfoBar or SnackBar.
class HistoryRawStateBanner extends StatelessWidget {
  const HistoryRawStateBanner({
    super.key,
    this.isLoading = false,
    this.isUnavailable = false,
    this.error,
    this.isEmpty = false,
    this.emptyMessage,
    this.onRetry,
  });

  final bool isLoading;
  final bool isUnavailable;
  final Object? error;
  final bool isEmpty;
  final String? emptyMessage;
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final typography = theme.typography;
    final secondaryColor = theme.resources.textFillColorSecondary;

    if (isUnavailable) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 12.0),
        child: Text(
          s.historyFeatureUnavailable,
          style: typography.body?.copyWith(color: secondaryColor),
        ),
      );
    }

    if (isLoading) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 16.0),
        child: LayoutBuilder(
          builder: (context, constraints) {
            if (constraints.maxWidth < 60.0) {
              return const Align(
                alignment: AlignmentDirectional.centerStart,
                child: SizedBox(
                  width: 18,
                  height: 18,
                  child: ProgressRing(strokeWidth: 2.5),
                ),
              );
            }
            return Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                const SizedBox(
                  width: 18,
                  height: 18,
                  child: ProgressRing(strokeWidth: 2.5),
                ),
                const SizedBox(width: 10),
                Flexible(
                  child: Text(
                    s.historyLoading,
                    style: typography.body,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            );
          },
        ),
      );
    }

    if (error != null) {
      final errorText = error is RequestFailure
          ? requestFailureMessage(s, error! as RequestFailure)
          : s.historyUnknownError;
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 12.0),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(s.historyLoadFailed, style: typography.bodyStrong),
            const SizedBox(height: 4),
            Text(
              errorText,
              style: typography.caption?.copyWith(color: secondaryColor),
              maxLines: 3,
              overflow: TextOverflow.ellipsis,
            ),
            if (onRetry != null) ...[
              const SizedBox(height: 10),
              Button(onPressed: onRetry, child: Text(s.retry)),
            ],
          ],
        ),
      );
    }

    if (isEmpty) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 12.0),
        child: Text(
          emptyMessage ?? s.historyNoDataForPeriod,
          style: typography.body?.copyWith(color: secondaryColor),
        ),
      );
    }

    return const SizedBox.shrink();
  }
}

/// Formats a millisecond duration into a compact human-readable string.
String formatDurationMs(int ms) {
  if (ms <= 0) return '0s';
  if (ms < 1000) return '<1s';

  final totalSeconds = ms ~/ 1000;
  if (totalSeconds < 60) {
    return '${totalSeconds}s';
  }

  final totalMinutes = totalSeconds ~/ 60;
  final seconds = totalSeconds % 60;
  if (totalMinutes < 60) {
    return seconds > 0 ? '${totalMinutes}m ${seconds}s' : '${totalMinutes}m';
  }

  final hours = totalMinutes ~/ 60;
  final minutes = totalMinutes % 60;
  return minutes > 0 ? '${hours}h ${minutes}m' : '${hours}h';
}

/// Formats an RFC3339 timestamp string into local `HH:mm`, falling back to
/// [rfc3339] if unparseable.
String formatLocalTime(String rfc3339) {
  final parsed = DateTime.tryParse(rfc3339)?.toLocal();
  if (parsed == null) return rfc3339;
  final hour = parsed.hour.toString().padLeft(2, '0');
  final minute = parsed.minute.toString().padLeft(2, '0');
  return '$hour:$minute';
}

/// Formats a percentage on the 0..100 scale to one decimal place.
String formatPercent(double pct) {
  if (!pct.isFinite || pct.abs() < 0.05) return '0.0%';
  return '${pct.toStringAsFixed(1)}%';
}

/// Formats an optional percentage delta on the 0..100 scale with an explicit
/// sign, or an em dash when unavailable.
String formatDeltaPct(double? pct) {
  if (pct == null || !pct.isFinite) return '\u2014';
  if (pct.abs() < 0.05) return '0.0%';
  if (pct > 0) return '+${pct.toStringAsFixed(1)}%';
  return '${pct.toStringAsFixed(1)}%';
}

/// Formats a chart rank change or marks brand-new entries.
String formatRankDelta(
  int? delta,
  bool isNewEver, {
  String newLabel = 'New',
}) {
  if (isNewEver) return newLabel;
  if (delta == null) return '\u2014';
  if (delta > 0) return '+$delta';
  if (delta < 0) return '$delta';
  return '=';
}

/// Formats an hour in 0..23 as `HH:00`.
String formatHourLabel(int hour) {
  final clamped = hour.clamp(0, 23);
  return '${clamped.toString().padLeft(2, '0')}:00';
}

/// Formats a 0-based Monday-first weekday index (`0` = Mon .. `6` = Sun).
String formatWeekdayLabel(int dow) {
  const names = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
  if (dow < 0 || dow >= names.length) return 'Day $dow';
  return names[dow];
}

/// Formats [HistoryPlaySourceContext] into a concise English label.
String formatPlaySourceContext(HistoryPlaySourceContext sourceContext) {
  return switch (sourceContext) {
    HistoryPlaySourceContext.album => 'Album',
    HistoryPlaySourceContext.playlist => 'Playlist',
    HistoryPlaySourceContext.mix => 'Mix',
    HistoryPlaySourceContext.cosmos => 'Cosmos',
    HistoryPlaySourceContext.search => 'Search',
    HistoryPlaySourceContext.queue => 'Queue',
    HistoryPlaySourceContext.unknown => 'Unknown',
  };
}

/// Formats [HistoryPlayOutcome] into a concise English label.
String formatPlayOutcome(HistoryPlayOutcome outcome) {
  return switch (outcome) {
    HistoryPlayOutcome.playedThrough => 'Completed',
    HistoryPlayOutcome.partial => 'Partial',
    HistoryPlayOutcome.skipped => 'Skipped',
  };
}

/// Extracts a strongly typed History route parameter from `$router.parameter`
/// or [ModalRoute.of(context)?.settings.arguments], automatically unwrapping
/// [RouterTransitionParameter] when present.
T? extractHistoryRouteParameter<T>(Object? raw) {
  if (raw is T) return raw;
  if (raw is RouterTransitionParameter && raw.parameters is T) {
    return raw.parameters as T;
  }
  return null;
}
