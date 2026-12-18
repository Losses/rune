import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';
import 'package:intl/intl.dart' show DateFormat, NumberFormat;
import 'package:material_color_utilities/material_color_utilities.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/color_brightness.dart';
import '../../../utils/history/history_formatters.dart';
import '../../../utils/l10n.dart';
import 'history_interaction.dart';
import 'history_metro.dart';

part 'history_dials.dart';
part 'history_month_grid.dart';
part 'history_sound_bands.dart';

/// One mark on a History chart. [description] includes the complete units,
/// date and (where applicable) previous value, even when axis labels thin out.
typedef HistoryColumn = ({String label, String description, double value});

/// Shared accessible plot. A chart is one stop in the page's tab order, with
/// adjustable semantics for screen readers. The pointer, arrow keys and
/// accessibility gestures all use the same index and activation callback.
class HistoryPlot extends StatefulWidget {
  const HistoryPlot({
    super.key,
    required this.label,
    this.focusNode,
    required this.count,
    required this.describe,
    required this.hitTest,
    required this.painter,
    required this.height,
    this.readoutHeight,
    this.readoutWidth,
    this.expandReadout = false,
    this.initial = 0,
    this.selected,
    this.stride = 1,
    this.onInspect,
    this.onSelected,
  });

  final String label;
  final FocusNode? focusNode;
  final int count;
  final int initial;
  final int? selected;
  final int stride;
  final String Function(int) describe;
  final int? Function(Offset, Size) hitTest;

  /// Reveals a new cursor position for keyboard or accessibility navigation.
  /// A pointer preview must never scroll the underlying chart.
  final ValueChanged<int>? onInspect;
  final ValueChanged<int>? onSelected;
  final CustomPainter Function(int?) painter;
  final double height;

  /// Space for a persistent value above the plot. Bounded overview charts
  /// use a temporary overlay instead, leaving their hit area unchanged.
  final double? readoutHeight;

  /// When a strip has room beside the chart, place the value there instead.
  final double? readoutWidth;

  /// Let a narrow, short plot place the inspected value below its marks
  /// instead of truncating the single-line overlay.
  final bool expandReadout;

  @override
  State<HistoryPlot> createState() => _PlotState();
}

class _PlotState extends State<HistoryPlot> {
  int? _hover;
  int? _cursor;
  bool _focused = false;
  bool _dismissed = false;
  bool _inspectBelow = false;
  int get _index =>
      (_hover ?? _cursor ?? widget.initial).clamp(0, widget.count - 1);
  bool get _canToggle =>
      widget.onSelected == null &&
      widget.readoutHeight == null &&
      widget.height >= historyActionExtent;
  bool get _showValue =>
      widget.readoutHeight != null ||
      _hover != null ||
      (!_dismissed && (_focused || _cursor != null));
  bool _wouldHide(int index) =>
      _canToggle &&
      !_dismissed &&
      (_cursor ?? (_focused ? widget.initial : null)) == index;

  @override
  void didUpdateWidget(HistoryPlot oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.count != widget.count) {
      _cursor = null;
      _hover = null;
      _dismissed = false;
    } else if (oldWidget.selected != widget.selected) {
      _cursor = widget.selected?.clamp(0, widget.count - 1);
      _hover = null;
      _dismissed = false;
    }
  }

  void _move(int index) {
    setState(() {
      _hover = null;
      _dismissed = false;
      _cursor = index.clamp(0, widget.count - 1);
    });
    widget.onInspect?.call(_index);
    _revealReadout();
  }

  // A transient readout is also available to switch and screen reader users.
  // Hiding it keeps the current bin so the next adjustment starts there.
  void _activate(int index) {
    if (widget.onSelected case final select?) {
      setState(() {
        _hover = null;
        _dismissed = false;
        _cursor = index.clamp(0, widget.count - 1);
      });
      select(index);
    } else if (_wouldHide(index)) {
      setState(() {
        _hover = null;
        _dismissed = true;
      });
    } else if (!_canToggle && _cursor == index) {
      setState(() => _cursor = null);
    } else {
      _move(index);
    }
  }

  // A keyboard or touch selection can add several wrapped lines at the
  // bottom of a short viewport. Keep the marks and their value together.
  // Hovering and long-press previews must never move the surrounding page.
  void _revealReadout() {
    if (!widget.expandReadout) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _dismissed || (_cursor == null && !_focused)) return;
      final scroll = Scrollable.maybeOf(context, axis: Axis.vertical);
      final target = context.findRenderObject();
      if (scroll == null ||
          target is! RenderBox ||
          target.size.height > scroll.position.viewportDimension) {
        return;
      }
      scroll.position.ensureVisible(
        target,
        alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
      );
    });
  }

  KeyEventResult _key(FocusNode node, KeyEvent event) {
    final keyboard = HardwareKeyboard.instance;
    if (event is KeyUpEvent ||
        keyboard.isControlPressed ||
        keyboard.isAltPressed ||
        keyboard.isMetaPressed ||
        keyboard.isShiftPressed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    final next = switch (key) {
      LogicalKeyboardKey.arrowLeft => _index - 1,
      LogicalKeyboardKey.arrowRight => _index + 1,
      LogicalKeyboardKey.arrowUp => _index - widget.stride,
      LogicalKeyboardKey.arrowDown => _index + widget.stride,
      LogicalKeyboardKey.home => 0,
      LogicalKeyboardKey.end => widget.count - 1,
      _ => null,
    };
    if (next != null) {
      _move(next);
    } else if (key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter ||
        key == LogicalKeyboardKey.select ||
        key == LogicalKeyboardKey.space) {
      if (widget.onSelected == null && !_canToggle) {
        return KeyEventResult.ignored;
      }
      if (event is KeyDownEvent) _activate(_index);
    } else {
      return KeyEventResult.ignored;
    }
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    if (widget.count <= 0) return const SizedBox.shrink();
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final index = _index;
    final interactive = widget.onSelected != null;
    final text = widget.describe(index);
    final readout = widget.readoutHeight;
    final inspect = _showValue;
    final inline = widget.expandReadout && readout == null;
    final plot = Semantics(
      container: true,
      focusable: true,
      focused: _focused,
      slider: true,
      label: widget.label,
      value: text,
      hint: interactive ? s.historyArrowKeys : s.historyInspectChart,
      increasedValue: index + 1 < widget.count
          ? widget.describe(index + 1)
          : null,
      decreasedValue: index > 0 ? widget.describe(index - 1) : null,
      onIncrease: index + 1 < widget.count ? () => _move(index + 1) : null,
      onDecrease: index > 0 ? () => _move(index - 1) : null,
      onTap: interactive || _canToggle ? () => _activate(index) : null,
      onTapHint: !_canToggle
          ? null
          : _wouldHide(index)
          ? s.historyHideChartValue
          : s.historyShowChartValue,
      excludeSemantics: true,
      child: Focus(
        focusNode: widget.focusNode,
        onKeyEvent: _key,
        onFocusChange: (hasFocus) {
          setState(() {
            _focused = hasFocus;
            _dismissed = false;
            if (!hasFocus) _cursor = null;
          });
          if (hasFocus) _revealReadout();
        },
        child: SizedBox(
          width: double.infinity,
          height: widget.height,
          child: LayoutBuilder(
            builder: (context, constraints) {
              final size = constraints.biggest;
              int? hit(Offset point) => widget.hitTest(point, size);
              void inspectAt(Offset point) {
                final next = hit(point);
                final below = point.dy < size.height * .4;
                if (_hover == next && below == _inspectBelow) return;
                setState(() {
                  _hover = next;
                  _inspectBelow = below;
                });
              }

              void clearPreview() {
                if (_hover != null) setState(() => _hover = null);
              }

              return MouseRegion(
                cursor: interactive
                    ? SystemMouseCursors.click
                    : SystemMouseCursors.precise,
                onHover: (event) => inspectAt(event.localPosition),
                onExit: (_) => clearPreview(),
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  excludeFromSemantics: true,
                  // Let ordinary swipes scroll the page. Only a held touch
                  // scrubs through marks without opening the selected report.
                  onLongPressStart: (d) => inspectAt(d.localPosition),
                  onLongPressMoveUpdate: (d) => inspectAt(d.localPosition),
                  onLongPressEnd: (_) => clearPreview(),
                  onLongPressCancel: clearPreview,
                  onTapUp: (details) {
                    final next = hit(details.localPosition);
                    if (next != null) _activate(next);
                  },
                  child: DecoratedBox(
                    position: DecorationPosition.foreground,
                    decoration: BoxDecoration(
                      border: _focused
                          ? Border.all(color: historyAccent(context), width: 2)
                          : null,
                    ),
                    child: Stack(
                      fit: StackFit.expand,
                      children: [
                        RepaintBoundary(
                          child: CustomPaint(
                            painter: widget.painter(inspect ? index : null),
                          ),
                        ),
                        if (readout == null &&
                            !inline &&
                            inspect &&
                            size.height > 42)
                          IgnorePointer(
                            child: Align(
                              alignment: _hover != null && _inspectBelow
                                  ? Alignment.bottomCenter
                                  : Alignment.topCenter,
                              child: Container(
                                color: theme
                                    .resources
                                    .solidBackgroundFillColorBase,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 6,
                                  vertical: 3,
                                ),
                                child: Text(
                                  text,
                                  textAlign: TextAlign.center,
                                  style: theme.typography.caption,
                                  maxLines: size.height > 100 ? 3 : 1,
                                  overflow: TextOverflow.ellipsis,
                                ),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
              );
            },
          ),
        ),
      ),
    );
    if (readout == null && !inline) return plot;
    final width = widget.readoutWidth;
    // The slider already announces this exact text as its value.
    final value = ExcludeSemantics(
      child: SizedBox(
        width: width,
        height: readout,
        child: Text(
          text,
          style: inline
              ? HistoryMetro.of(context).type(12)
              : theme.typography.caption,
        ),
      ),
    );
    if (inline) {
      return Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          plot,
          if (inspect) ...[const SizedBox(height: 4), value],
        ],
      );
    }
    if (width != null) {
      return Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Expanded(child: plot),
          const SizedBox(width: 8),
          value,
        ],
      );
    }
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [value, const SizedBox(height: 4), plot],
    );
  }
}

class _Ink {
  _Ink(BuildContext context)
    : theme = FluentTheme.of(context),
      metro = HistoryMetro.of(context),
      scale = MediaQuery.textScalerOf(context).scale(12) / 12,
      highContrast = MediaQuery.highContrastOf(context),
      direction = Directionality.of(context);

  final FluentThemeData theme;
  final HistoryMetro metro;
  Color get accent => metro.accent;
  final double scale;
  final bool highContrast;
  final TextDirection direction;
  Color get foreground => theme.resources.textFillColorPrimary;
  Color get secondary =>
      highContrast ? foreground : theme.resources.textFillColorSecondary;
  Color get muted => foreground.withValues(alpha: highContrast ? 0.62 : 0.24);
  Color get grid => foreground.withValues(alpha: highContrast ? 0.28 : 0.08);

  // Marks are drawn on a canvas to keep a year of cells out of the render
  // tree. Labels honor the type ramp and are culled when they cannot fit.
  void label(
    Canvas canvas,
    String text,
    Offset center,
    double maxWidth, {
    Color? color,
    double fontSize = 12,
    FontWeight? weight,
  }) {
    if (maxWidth <= 0 || text.isEmpty) return;
    final painter = TextPainter(
      text: TextSpan(
        text: text,
        style: metro.type(
          fontSize * scale,
          color: color ?? secondary,
          weight: weight ?? FontWeight.w400,
          height: 1.1,
          tabular: true,
        ),
      ),
      textDirection: direction,
      maxLines: 1,
    )..layout();
    if (painter.width <= maxWidth) {
      painter.paint(
        canvas,
        center - Offset(painter.width / 2, painter.height / 2),
      );
    }
    painter.dispose();
  }
}

/// Period columns with optional previous-period ticks and a mean rule.
class HistoryColumns extends StatelessWidget {
  const HistoryColumns({
    super.key,
    required this.items,
    this.height = 190,
    this.selected,
    this.onSelected,
    this.previous,
    this.average,
    this.maximumValue,
    this.formatValue,
    this.colors,
    this.painter,
    required this.label,
  }) : assert(maximumValue == null || maximumValue > 0);

  /// Override the natural peak, e.g. for a fixed percentage axis.
  final double? maximumValue;
  final String Function(double)? formatValue;
  final List<Color>? colors;

  /// Custom ink for a specialized series. Gesture, focus and semantic values
  /// stay on the same plot, with the current cursor in data coordinates.
  final CustomPainter Function(int?)? painter;
  final String label;
  final List<HistoryColumn> items;
  final List<double>? previous;
  final double? average;
  final double height;
  final int? selected;
  final ValueChanged<int>? onSelected;

  @override
  Widget build(BuildContext context) {
    if (items.isEmpty) return const SizedBox.shrink();
    final ink = _Ink(context);
    var peak = 0;
    for (var i = 1; i < items.length; i++) {
      if (items[i].value > items[peak].value) peak = i;
    }
    final highlight = (selected ?? peak).clamp(0, items.length - 1);
    final format =
        formatValue ??
        NumberFormat.compact(locale: verifiedHistoryDateLocale(context)).format;
    return HistoryPlot(
      label: label,
      count: items.length,
      height: height,
      initial: highlight,
      onSelected: onSelected,
      describe: (i) => items[i].description,
      hitTest: (p, size) => size.width <= 0
          ? null
          : (p.dx / size.width * items.length).floor().clamp(
              0,
              items.length - 1,
            ),
      painter:
          painter ??
          (cursor) => _ColumnsPainter(
            items,
            previous,
            average,
            cursor ?? highlight,
            ink,
            format,
            maximumValue,
            colors,
          ),
    );
  }
}

class _ColumnsPainter extends CustomPainter {
  const _ColumnsPainter(
    this.items,
    this.previous,
    this.average,
    this.highlight,
    this.ink,
    this.format,
    this.maximumValue,
    this.colors,
  );
  final List<HistoryColumn> items;
  final List<double>? previous;
  final double? average;
  final int highlight;
  final _Ink ink;
  final String Function(double) format;
  final double? maximumValue;
  final List<Color>? colors;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final gutter = math.min(
      items.length > 16 ? 2.0 : 4.0,
      size.width / items.length * .4,
    );
    final step = (size.width + gutter) / items.length;
    final width = step - gutter;
    final maxValue =
        maximumValue ??
        [
          for (final item in items) item.value,
          ...?previous,
          ?average,
        ].where((v) => v.isFinite).fold<double>(0.0001, math.max);
    final labelHeight = math.min(size.height * .22, 22.0 * ink.scale);
    final base = size.height - labelHeight;
    final top = labelHeight;
    double y(double value) =>
        base -
        (base - top) * (value.isFinite ? value / maxValue : 0).clamp(0.0, 1.0);
    final oneLetter = items.every((e) => e.label.characters.length <= 1);
    final skip = math.max(1, ((oneLetter ? 12 : 30) * ink.scale / step).ceil());
    final paint = Paint();
    for (var i = 0; i < items.length; i++) {
      final x = (i + .5) * step - gutter / 2;
      final item = items[i];
      final hi = i == highlight;
      final bar = Rect.fromLTRB(
        x - width / 2,
        y(item.value),
        x + width / 2,
        base,
      );
      final color = colors != null && i < colors!.length
          ? colors![i]
          : hi
          ? ink.accent
          : ink.metro.bar;
      canvas.drawRect(bar, paint..color = color);
      if (hi && ink.highContrast) {
        canvas.drawLine(
          Offset(bar.left, base),
          Offset(bar.right, base),
          paint
            ..color = ink.foreground
            ..strokeWidth = 2,
        );
      }
      if (previous != null && i < previous!.length && previous![i] > 0) {
        final tick = y(previous![i]);
        canvas.drawLine(
          Offset(bar.left, tick),
          Offset(bar.right, tick),
          paint
            ..color = hi && tick >= bar.top
                ? historyOnColor(color)
                : ink.foreground
            ..strokeWidth = 1.5,
        );
      }
      if (i % skip == 0) {
        final available = math.min(
          step * skip,
          math.min(x, size.width - x) * 2,
        );
        ink.label(
          canvas,
          item.label,
          Offset(x, base + labelHeight / 2),
          available,
          color: hi ? ink.metro.ink : ink.metro.muted,
          weight: hi ? FontWeight.w600 : FontWeight.w400,
        );
      }
    }
    canvas.drawLine(
      Offset(0, base + .5),
      Offset(size.width, base + .5),
      paint
        ..color = ink.metro.hairline
        ..strokeWidth = 1,
    );
    if (average != null && average! > 0) {
      final mid = y(average!);
      for (double x = 0; x < size.width; x += 7) {
        canvas.drawLine(
          Offset(x, mid),
          Offset(math.min(x + 3, size.width), mid),
          paint
            ..color = ink.secondary
            ..strokeWidth = 1,
        );
      }
    }
    if (highlight >= 0 &&
        highlight < items.length &&
        items[highlight].value > 0 &&
        labelHeight >= 14 * ink.scale) {
      final item = items[highlight];
      final label = format(item.value);
      final extent = math.min(size.width / 2, label.length * 5 * ink.scale);
      final x = (highlight + .5) * step - gutter / 2;
      final previousValue = previous?.elementAtOrNull(highlight) ?? 0;
      final top = math.min(y(item.value), y(previousValue));
      ink.label(
        canvas,
        label,
        Offset(x.clamp(extent, size.width - extent), top - labelHeight * .54),
        size.width,
        color: ink.foreground,
        weight: FontWeight.w600,
      );
    }
  }

  @override
  bool shouldRepaint(_ColumnsPainter old) =>
      old.items != items ||
      old.previous != previous ||
      old.average != average ||
      old.colors != colors ||
      old.maximumValue != maximumValue ||
      old.format != format ||
      old.highlight != highlight ||
      old.ink != ink;
}
