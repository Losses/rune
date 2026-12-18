import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart' show OverflowBoxFit;
import 'package:flutter/services.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../../providers/history_scope.dart';
import '../../../providers/responsive_providers.dart';
import '../../../utils/api/request_failure.dart';
import '../../../utils/dialogs/show_history_period_dialog.dart'
    show showHistoryPeriodDialog;
import '../../../utils/history/history_formatters.dart';
import '../../../utils/history/history_layout.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/router_transition_parameter.dart';
import '../../../widgets/navigation_bar/page_content_frame.dart';
import '../../../widgets/section/section_container.dart';
import '../../../widgets/smooth_horizontal_scroll.dart';

import 'history_interaction.dart';
import 'history_metro.dart';

export 'history_interaction.dart';
export '../../../utils/history/history_formatters.dart';
export '../../../utils/history/history_layout.dart' show historyUsesPanorama;

/// Layout metrics provided by [HistoryStageScrollView] to descendant History
/// panes and sections.
class HistoryStageLayoutScope extends InheritedWidget {
  const HistoryStageLayoutScope({
    super.key,
    required this.isHorizontal,
    required this.paneWidth,
    required this.availableHeight,
    this.viewportHeight = double.infinity,
    required super.child,
  });

  final bool isHorizontal;
  final double paneWidth;
  final double availableHeight;
  final double viewportHeight;

  /// Compact panoramas tighten the vertical rhythm across every pane.
  bool get compact => isHorizontal && viewportHeight < 660;

  static HistoryStageLayoutScope? maybeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<HistoryStageLayoutScope>();
  }

  static HistoryStageLayoutScope of(BuildContext context) {
    final scope = maybeOf(context);
    assert(scope != null, 'No HistoryStageLayoutScope found in context');
    return scope!;
  }

  /// Measure the pane outside its entrance transform. This keeps the
  /// parallax origin stable until the first scroll, even at non-unit zoom.
  static Rect? paneBounds(BuildContext context) {
    final anchor = context
        .getElementForInheritedWidgetOfExactType<_PaneAnchor>();
    final box = (anchor ?? context).findRenderObject();
    if (box is! RenderBox || !box.hasSize) return null;
    final overlay = Overlay.maybeOf(
      context,
      rootOverlay: true,
    )?.context.findRenderObject();
    return MatrixUtils.transformRect(
      box.getTransformTo(overlay),
      Offset.zero & box.size,
    );
  }

  /// Bounds of the enclosing scroll viewport in the same coordinate space as
  /// [paneBounds], so panes clipped behind a fixed header are treated as hidden.
  static Rect? viewportBounds(BuildContext context) {
    final box = Scrollable.maybeOf(context)?.context.findRenderObject();
    if (box is! RenderBox || !box.hasSize) return null;
    final overlay = Overlay.maybeOf(
      context,
      rootOverlay: true,
    )?.context.findRenderObject();
    return MatrixUtils.transformRect(
      box.getTransformTo(overlay),
      Offset.zero & box.size,
    );
  }

  @override
  bool updateShouldNotify(HistoryStageLayoutScope oldWidget) {
    return isHorizontal != oldWidget.isHorizontal ||
        paneWidth != oldWidget.paneWidth ||
        availableHeight != oldWidget.availableHeight ||
        viewportHeight != oldWidget.viewportHeight;
  }
}

class _PaneAnchor extends InheritedWidget {
  const _PaneAnchor({super.key, required super.child});

  @override
  bool updateShouldNotify(_PaneAnchor oldWidget) => false;
}

/// History follows the library panorama on wide displays. On phones, short
/// strips, or when text has outgrown the available height there is one vertical
/// reading order. All measurements use the space left by [PageContentFrame].
class HistoryStageScrollView extends StatelessWidget {
  const HistoryStageScrollView({
    super.key,
    this.children,
    this.builder,
    this.showCompactPeriodButton = true,
    this.padding,
    this.controller,
  }) : assert((children == null) != (builder == null));

  final List<Widget>? children;
  final List<Widget> Function(BuildContext context, bool isHorizontal)? builder;
  final bool showCompactPeriodButton;
  final EdgeInsets? padding;
  final SmoothScrollController? controller;

  @override
  Widget build(BuildContext context) {
    return PageContentFrame(
      builder: (context) => DeviceTypeBuilder(
        deviceType: DeviceType.values,
        builder: (context, breakpoint) {
          final base = getScrollContainerPadding(context);
          final scale = MediaQuery.textScalerOf(context).scale(16) / 16;
          return LayoutBuilder(
            builder: (context, constraints) {
              final usable = constraints.maxWidth - base.horizontal;
              final height = constraints.maxHeight - base.vertical;
              final horizontal = historyUsesPanorama(
                breakpoint,
                usable,
                height,
                scale,
              );
              final gutter = usable < 200 ? 4.0 : (height < 200 ? 8.0 : 16.0);
              final pad =
                  padding ??
                  EdgeInsets.fromLTRB(
                    base.left + (horizontal ? 40 : gutter),
                    horizontal ? (height < 660 ? 10 : 20) : gutter / 2,
                    // On narrow desktop panes the scrollbar's hit area
                    // otherwise consumes the last few marks of a chart.
                    base.right +
                        (horizontal
                            ? 120
                            : math.max(gutter, desktopScrollbarGutterFor())),
                    base.bottom + (horizontal ? (height < 660 ? 20 : 30) : 18),
                  );
              final bodyWidth = (constraints.maxWidth - pad.horizontal).clamp(
                0.0,
                620.0,
              );
              return HistoryStageLayoutScope(
                isHorizontal: horizontal,
                viewportHeight: height,
                paneWidth: horizontal ? 360 : bodyWidth,
                availableHeight: horizontal
                    ? math.max(0, constraints.maxHeight - pad.vertical)
                    : double.infinity,
                child: Builder(
                  builder: (context) {
                    final items = children ?? builder!(context, horizontal);
                    final panes = <Widget>[
                      for (var i = 0; i < items.length; i++)
                        _PaneAnchor(
                          key: items[i].key == null
                              ? null
                              : ValueKey(items[i].key),
                          child: HistoryEntrance(
                            index: i,
                            horizontal: horizontal,
                            child: RepaintBoundary(child: items[i]),
                          ),
                        ),
                    ];
                    return FocusTraversalGroup(
                      policy: WidgetOrderTraversalPolicy(),
                      child: horizontal
                          ? SmoothHorizontalScroll(
                              controller: controller,
                              builder: (context, scrollController) =>
                                  _HistoryScroll(
                                    horizontal: true,
                                    padding: pad,
                                    controller: scrollController,
                                    child: Row(
                                      spacing: 80,
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      children: panes,
                                    ),
                                  ),
                            )
                          : _HistoryScroll(
                              horizontal: false,
                              padding: pad,
                              child: Align(
                                alignment: AlignmentDirectional.topCenter,
                                child: SizedBox(
                                  width: bodyWidth,
                                  child: Column(
                                    mainAxisSize: MainAxisSize.min,
                                    crossAxisAlignment:
                                        CrossAxisAlignment.stretch,
                                    children: [
                                      if (showCompactPeriodButton &&
                                          historyPeriodInPage(
                                            context.watch<ResponsiveProvider>(),
                                          ))
                                        const _CompactHistoryPeriodBar(),
                                      ...panes,
                                    ],
                                  ),
                                ),
                              ),
                            ),
                    );
                  },
                ),
              );
            },
          );
        },
      ),
    );
  }
}

class _HistoryScroll extends StatefulWidget {
  const _HistoryScroll({
    required this.horizontal,
    required this.padding,
    required this.child,
    this.controller,
  });

  final bool horizontal;
  final EdgeInsets padding;
  final ScrollController? controller;
  final Widget child;

  @override
  State<_HistoryScroll> createState() => _HistoryScrollState();
}

bool _isPlainKeyPress(KeyEvent event) {
  final keys = HardwareKeyboard.instance;
  return event is! KeyUpEvent &&
      !keys.isMetaPressed &&
      !keys.isControlPressed &&
      !keys.isShiftPressed &&
      !keys.isAltPressed;
}

KeyEventResult _scrollHistoryTo(
  BuildContext context,
  ScrollController controller,
  double target,
) {
  final position = controller.position;
  final offset = target.clamp(
    position.minScrollExtent,
    position.maxScrollExtent,
  );
  if (MediaQuery.disableAnimationsOf(context) ||
      MediaQuery.accessibleNavigationOf(context)) {
    controller.jumpTo(offset);
  } else {
    controller.animateTo(
      offset,
      duration: const Duration(milliseconds: 220),
      curve: Curves.easeOutQuint,
    );
  }
  return KeyEventResult.handled;
}

class _HistoryScrollState extends State<_HistoryScroll> {
  final _vertical = ScrollController();
  ScrollController get _controller => widget.controller ?? _vertical;

  @override
  void dispose() {
    _vertical.dispose();
    super.dispose();
  }

  KeyEventResult _handleKey(FocusNode node, KeyEvent event) {
    if (!_isPlainKeyPress(event) || !_controller.hasClients) {
      return KeyEventResult.ignored;
    }
    final position = _controller.position;
    final step = position.viewportDimension * 0.85;
    final target = switch (event.logicalKey) {
      LogicalKeyboardKey.home => position.minScrollExtent,
      LogicalKeyboardKey.end => position.maxScrollExtent,
      LogicalKeyboardKey.pageUp => position.pixels - step,
      LogicalKeyboardKey.pageDown => position.pixels + step,
      _ => null,
    };
    if (target == null) return KeyEventResult.ignored;
    return _scrollHistoryTo(context, _controller, target);
  }

  @override
  Widget build(BuildContext context) {
    return Focus(
      skipTraversal: true,
      onKeyEvent: _handleKey,
      child: SingleChildScrollView(
        scrollDirection: widget.horizontal ? Axis.horizontal : Axis.vertical,
        controller: _controller,
        padding: widget.padding,
        child: widget.child,
      ),
    );
  }
}

// Keep a pane's heading stationary while the user reads an overflowing body.
// Listen on the heading alone so plots retain their own arrow-key controls.
class _PaneScroll {
  final controller = ScrollController();

  static KeyEventResult fromHeading(FocusNode node, KeyEvent event) {
    if (!_isPlainKeyPress(event)) return KeyEventResult.ignored;
    final direction = switch (event.logicalKey) {
      LogicalKeyboardKey.arrowUp => -1,
      LogicalKeyboardKey.arrowDown => 1,
      _ => 0,
    };
    if (direction == 0) return KeyEventResult.ignored;
    final context = node.context!;
    final controller = context.read<_PaneScroll>().controller;
    if (controller.positions.length != 1) return KeyEventResult.ignored;
    final position = controller.position;
    if (!position.hasContentDimensions ||
        position.maxScrollExtent <= position.minScrollExtent) {
      return KeyEventResult.ignored;
    }
    return _scrollHistoryTo(
      context,
      controller,
      position.pixels + direction * position.viewportDimension * 0.75,
    );
  }
}

/// Shared pane heading. Tappable headings use the same tab order, focus ring
/// and accessible activation as chart marks. The heading is part of the pane, so
/// scrolling the panorama moves the type and its content as one.
class HistoryStageSection extends StatelessWidget {
  const HistoryStageSection({
    super.key,
    required this.title,
    required this.child,
    this.onTitleTap,
    this.titleInset = 0,
    this.width = 360,
    this.desktopOrientation = SectionTitleOrientation.vertical,
  });

  final String title;
  final Widget child;
  final VoidCallback? onTitleTap;
  final double titleInset;
  final double width;
  final SectionTitleOrientation desktopOrientation;

  /// Header and content must agree on the occupied height. Large type and
  /// high contrast turn the overlaid title into a separate line.
  static ({double size, double slot, bool overlap}) headingMetrics(
    BuildContext context, {
    SectionTitleOrientation orientation = SectionTitleOrientation.horizontal,
    bool actionable = true,
  }) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final horizontal = layout?.isHorizontal ?? false;
    final paneWidth = layout?.paneWidth ?? 360;
    final vertical =
        horizontal && orientation == SectionTitleOrientation.vertical;
    final metro = HistoryMetro.of(context);
    final compact = layout?.compact ?? false;
    final scaler = MediaQuery.textScalerOf(context);
    final size = vertical
        ? (compact ? 52.0 : 64.0)
        : horizontal
        ? (compact ? 60.0 : 72.0)
        : (paneWidth * .157).clamp(24.0, 60.0);
    final em = scaler.scale(size);
    final overlap =
        !vertical &&
        !metro.highContrast &&
        scaler.scale(16) <= 20 &&
        (horizontal ||
            (paneWidth >= 280 &&
                orientation == SectionTitleOrientation.horizontal));
    final rawSlot = vertical
        ? 0.0
        : overlap
        ? em * (compact ? 28 / 60 : 34 / 72)
        : math.max(48.0, em * 1.08 + 3);
    final slot = horizontal && !vertical && overlap && actionable
        ? math.max(historyActionExtent, rawSlot)
        : rawSlot;
    return (size: size, slot: slot, overlap: overlap);
  }

  @override
  Widget build(BuildContext context) {
    final layout = HistoryStageLayoutScope.maybeOf(context);
    final horizontal = layout?.isHorizontal ?? false;
    final paneWidth = horizontal ? width : layout?.paneWidth ?? 360;
    final vertical =
        horizontal && desktopOrientation == SectionTitleOrientation.vertical;
    final metro = HistoryMetro.of(context);
    final (:size, :slot, :overlap) = headingMetrics(
      context,
      orientation: desktopOrientation,
      actionable: onTitleTap != null,
    );
    final em = MediaQuery.textScalerOf(context).scale(size);
    final gap = vertical ? (metro.highContrast ? em + 8 : 40.0) : 0.0;
    // Borrow space from the gap between phone sections. The letters may
    // overlap the artwork, but a tap or an accessibility activation on the
    // heading should never resolve to the first tile underneath it.
    final spacing = paneWidth < 180 ? 18.0 : 38.0;
    final leading = !horizontal && overlap && onTitleTap != null
        ? (historyActionExtent - slot).clamp(0.0, spacing)
        : 0.0;
    final compact = layout?.compact ?? false;
    final visualSlot = em * (compact ? 28 / 60 : 34 / 72);
    final headingLeading = horizontal && !vertical && overlap && onTitleTap != null
        ? (slot - visualSlot).clamp(0.0, historyActionExtent)
        : leading;
    final heading = _StageHeading(
      title: title,
      onPressed: onTitleTap,
      leading: headingLeading,
      vertical: vertical,
      overlap: overlap,
      fontSize: size,
      maxLength: vertical ? (layout?.availableHeight ?? 600) : paneWidth,
    );
    // Paint the first row over the lower part of the heading.
    final pane = Stack(
      alignment: AlignmentDirectional.topStart,
      clipBehavior: Clip.none,
      children: [
        PositionedDirectional(
          start: vertical
              ? (metro.highContrast ? 0 : gap - em / 2)
              : titleInset - .06 * em,
          top: 0,
          child: horizontal
              ? Focus(
                  canRequestFocus: false,
                  includeSemantics: false,
                  onKeyEvent: _PaneScroll.fromHeading,
                  child: heading,
                )
              : heading,
        ),
        Padding(
          padding: EdgeInsetsDirectional.only(start: gap, top: slot + leading),
          child: SizedBox(width: double.infinity, child: child),
        ),
      ],
    );
    return Padding(
      padding: horizontal
          ? EdgeInsets.zero
          : EdgeInsets.only(bottom: spacing - leading),
      child: SizedBox(
        width: paneWidth,
        child: horizontal
            ? Provider<_PaneScroll>(
                create: (_) => _PaneScroll(),
                dispose: (_, pane) => pane.controller.dispose(),
                child: pane,
              )
            : pane,
      ),
    );
  }
}

class _StageHeading extends StatefulWidget {
  const _StageHeading({
    required this.title,
    required this.onPressed,
    required this.leading,
    required this.vertical,
    required this.overlap,
    required this.fontSize,
    required this.maxLength,
  });

  final String title;
  final VoidCallback? onPressed;
  final double leading;
  final bool vertical;
  final bool overlap;
  final double fontSize;
  final double maxLength;

  @override
  State<_StageHeading> createState() => _StageHeadingState();
}

class _StageHeadingState extends State<_StageHeading> {
  bool _hovered = false;
  bool _focused = false;

  @override
  Widget build(BuildContext context) {
    final m = HistoryMetro.of(context);
    final vertical = widget.vertical;
    final isCjk = const {
      'zh',
      'ja',
      'ko',
    }.contains(Localizations.localeOf(context).languageCode);
    final color = _focused || m.highContrast
        ? m.ink
        : _hovered
        ? m.secondary
        : vertical
        ? m.verticalTitle
        : widget.overlap
        ? m.title
        : m.secondary;
    final text = vertical ? widget.title.toUpperCase() : widget.title;
    final upright = isCjk && vertical;
    Widget heading = Text(
      upright ? text.characters.join('\n') : text,
      maxLines: upright ? null : 1,
      softWrap: false,
      style: m.type(
        widget.fontSize,
        height: vertical || !widget.overlap ? 1 : .8,
        weight: vertical ? FontWeight.w800 : FontWeight.w600,
        tracking: vertical ? .01 : -.035,
        color: color,
      ),
    );
    if (vertical && !upright) {
      heading = RotatedBox(quarterTurns: 1, child: heading);
    }
    heading = ConstrainedBox(
      constraints: vertical
          ? BoxConstraints(maxHeight: widget.maxLength)
          : BoxConstraints(maxWidth: widget.maxLength),
      child: FittedBox(
        alignment: AlignmentDirectional.topStart,
        fit: BoxFit.scaleDown,
        child: heading,
      ),
    );
    final action = widget.onPressed;
    if (action == null) {
      return Semantics(
        header: true,
        label: widget.title,
        excludeSemantics: true,
        child: heading,
      );
    }
    if (widget.leading > 0) {
      heading = SizedBox(
        height: historyActionExtent,
        child: OverflowBox(
          fit: OverflowBoxFit.deferToChild,
          alignment: AlignmentDirectional.topStart,
          minHeight: 0,
          maxHeight: double.infinity,
          child: Padding(
            padding: EdgeInsets.only(top: widget.leading),
            child: heading,
          ),
        ),
      );
    }
    return HistoryAction(
      label: widget.title,
      header: true,
      showHoverDecoration: false,
      onFocusChange: (value) => setState(() => _focused = value),
      onHover: (value) => setState(() => _hovered = value),
      onPressed: action,
      child: heading,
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
    return Align(
      alignment: AlignmentDirectional.centerStart,
      child: HistoryAction(
        label: '${s.historyPeriodScope}, $label',
        tooltip: s.historyOpenPeriod,
        onPressed: () => showHistoryPeriodDialog(context),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: Text(
                  label,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: FluentTheme.of(context).typography.bodyStrong,
                ),
              ),
              const Icon(Symbols.keyboard_arrow_down, size: 18),
            ],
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

    if (!isHorizontal) {
      return SizedBox(width: double.infinity, child: content);
    }

    return LayoutBuilder(
      builder: (context, constraints) {
        final maxHeight = constraints.hasBoundedHeight
            ? constraints.maxHeight
            : layout!.availableHeight;
        return SizedBox(
          width:
              width ??
              (constraints.hasBoundedWidth ? constraints.maxWidth : 340),
          child: maxHeight.isFinite
              ? ConstrainedBox(
                  constraints: BoxConstraints(
                    maxHeight: math.max(0, maxHeight),
                  ),
                  child: SingleChildScrollView(
                    primary: false,
                    controller: context.watch<_PaneScroll?>()?.controller,
                    padding: EdgeInsetsDirectional.only(
                      end: desktopScrollbarGutterFor(),
                    ),
                    child: content,
                  ),
                )
              : content,
        );
      },
    );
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
    final captionColor = FluentTheme.of(
      context,
    ).resources.textFillColorSecondary;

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
      return Semantics(
        liveRegion: true,
        child: Padding(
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
        ),
      );
    }

    if (error != null) {
      final errorText = error is RequestFailure
          ? requestFailureMessage(s, error! as RequestFailure)
          : s.historyUnknownError;
      return Semantics(
        liveRegion: true,
        child: Padding(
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
