import 'dart:math' as math;

import 'package:flutter/foundation.dart' show ValueListenable, clampDouble;
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/status.dart';
import '../../utils/format_time.dart';
import '../../utils/playing_item.dart';
import '../../utils/api/seek.dart';
import '../../widgets/playback_controller/like_button.dart';

import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/request_capabilities.dart';
import '../capability_gate.dart';

import '../visualizer/lab/lab_progress_markers.dart';

import 'cover_wall_button.dart';
import 'track_title.dart';

class ControllerProgressBar extends StatelessWidget {
  const ControllerProgressBar({
    super.key,
    this.item,
    this.status,
    this.title,
  });

  final PlayingItem? item;
  final PlaybackStatusState? status;
  final String? title;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;

    final controllerProvider = Provider.of<PlaybackControllerProvider>(context);
    final entries = controllerProvider.availableEntries(context);
    final hiddenIndex = entries.indexWhere((entry) => entry.id == 'hidden');
    final reduceCount = (hiddenIndex - 6).clamp(0, 5);
    final seekCapability = capabilityForRequest(
      context,
      (capabilities) => capabilities.seekRequest,
    );

    Widget buildSlider(
      BuildContext controlContext, {
      required double duration,
      required double progressPercentage,
      required bool canSeek,
      required PlaybackStatusState? seekStatus,
      ValueListenable<({double progressSeconds, double progressPercentage})>?
      progressNotifier,
    }) {
      final sliderValue = progressPercentage * 100;
      final canAdjust = canSeek && seekStatus != null;
      final bar = ExcludeSemantics(
        child: withLabMarkers(
          controlContext,
          duration: duration,
          slider: ControllerProgressSlider(
            value: sliderValue,
            progressNotifier: progressNotifier,
            onChanged: canAdjust ? (value) => seek(value, seekStatus) : null,
          ),
        ),
      );
      return RepaintBoundary(
        child: CapabilityGate(
          capability: seekCapability,
          child: ProgressSliderSemantics(
            sliderValue: sliderValue,
            progressNotifier: progressNotifier,
            canAdjust: canAdjust,
            seekStatus: seekStatus,
            child: bar,
          ),
        ),
      );
    }

    Widget buildTimeLabels({
      required String elapsed,
      required String remaining,
    }) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            Text(
              elapsed,
              style: typography.caption,
            ),
            Text(
              remaining,
              style: typography.caption,
            ),
          ],
        ),
      );
    }

    return SmallerOrEqualTo(
      deviceType: DeviceType.tablet,
      builder: (context, isTable) {
        return Container(
          constraints: BoxConstraints(
            minWidth: 200,
            maxWidth: isTable ? 320 : 360 - reduceCount * 40,
          ),
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    Expanded(
                      child: TrackTitle(
                        title: title ?? status?.title ?? "",
                        style: typography.caption,
                        onPressed: showCoverArtWall,
                      ),
                    ),
                    Padding(
                      padding: const EdgeInsetsDirectional.only(start: 16),
                      child: LikeButton(item: item),
                    ),
                  ],
                ),
              ),
              if (status != null)
                Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    buildSlider(
                      context,
                      duration: status!.duration,
                      progressPercentage: status!.progressPercentage,
                      canSeek: status!.canSeek,
                      seekStatus: status,
                    ),
                    buildTimeLabels(
                      elapsed: formatTime(status!.progressSeconds),
                      remaining:
                          '-${formatTime(status!.duration - status!.progressSeconds)}',
                    ),
                  ],
                )
              else
                Builder(
                  builder: (builderContext) {
                    final provider = builderContext
                        .read<PlaybackStatusProvider>();
                    return Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Selector<
                          PlaybackStatusProvider,
                          ({double duration, bool canSeek})
                        >(
                          selector: (_, p) {
                            final s = p.playbackStatus;
                            return (duration: s.duration, canSeek: s.canSeek);
                          },
                          builder: (selectorContext, meta, _) => buildSlider(
                            selectorContext,
                            duration: meta.duration,
                            progressPercentage:
                                provider
                                    .progressNotifier
                                    .value
                                    .progressPercentage,
                            canSeek: meta.canSeek,
                            seekStatus: provider.playbackStatus,
                            progressNotifier: provider.progressNotifier,
                          ),
                        ),
                        Selector<PlaybackStatusProvider, double>(
                          selector: (_, p) => p.playbackStatus.duration,
                          builder: (_, duration, _) =>
                              _ControllerProgressBarTimeLabels(
                                progressNotifier: provider.progressNotifier,
                                duration: duration,
                                style: typography.caption,
                              ),
                        ),
                      ],
                    );
                  },
                ),
            ],
          ),
        );
      },
    );
  }
}

/// A lightweight, repaint-only progress slider matching `fluent_ui`'s
/// `Slider(style: SliderThemeData(useThumbBall: false))` pixel-for-pixel
/// without triggering `RenderObject.markNeedsSemanticsUpdate()` on progress
/// updates.
///
/// Accessibility semantics are owned by [_ProgressSliderSemantics] above this
/// widget.
class ControllerProgressSlider extends StatefulWidget {
  const ControllerProgressSlider({
    super.key,
    required this.value,
    required this.onChanged,
    this.progressNotifier,
    this.onChangeStart,
    this.onChangeEnd,
    this.min = 0.0,
    this.max = 100.0,
    this.style,
    this.mouseCursor = MouseCursor.defer,
  });

  final double value;
  final ValueListenable<({double progressSeconds, double progressPercentage})>?
  progressNotifier;
  final ValueChanged<double>? onChanged;
  final ValueChanged<double>? onChangeStart;
  final ValueChanged<double>? onChangeEnd;
  final double min;
  final double max;
  final SliderThemeData? style;
  final MouseCursor mouseCursor;

  static const double trackSidePadding = 10.0;
  static const double additionalActiveTrackHeight = 2.0;
  static const double defaultTrackHeight = 3.75;
  static const double defaultThumbRadius = 10.0;
  static const double thumbHalfHeight = 6.0;
  static const double thumbStrokeWidth = 8.0;

  @override
  State<ControllerProgressSlider> createState() =>
      _ControllerProgressSliderState();
}

class _ControllerProgressSliderState extends State<ControllerProgressSlider>
    with SingleTickerProviderStateMixin {
  final GlobalKey _paintKey = GlobalKey();
  late final ValueNotifier<double> _fractionNotifier;
  late final AnimationController _activationController;
  bool _hovered = false;
  bool _dragging = false;

  double? _currentTrackBoxWidth() {
    final renderObject = _paintKey.currentContext?.findRenderObject();
    if (renderObject is RenderBox && renderObject.hasSize) {
      return renderObject.size.width;
    }
    return null;
  }

  double _normalize(double value) {
    final span = widget.max - widget.min;
    if (span <= 0) return 0.0;
    return clampDouble((value - widget.min) / span, 0.0, 1.0);
  }

  double _denormalize(double fraction) {
    return widget.min + clampDouble(fraction, 0.0, 1.0) * (widget.max - widget.min);
  }

  double _fractionFromLocalDx(double dx, double width, TextDirection dir) {
    final trackWidth = width - 2 * ControllerProgressSlider.trackSidePadding;
    if (trackWidth <= 0) return 0.0;
    final raw = clampDouble(
      (dx - ControllerProgressSlider.trackSidePadding) / trackWidth,
      0.0,
      1.0,
    );
    return dir == TextDirection.rtl ? 1.0 - raw : raw;
  }

  void _onExternalProgress() {
    if (_dragging) return;
    final notifier = widget.progressNotifier;
    if (notifier == null) return;
    _fractionNotifier.value = clampDouble(
      notifier.value.progressPercentage,
      0.0,
      1.0,
    );
  }

  void _syncActivation(Duration duration) {
    final active = widget.onChanged != null && (_hovered || _dragging);
    _activationController.duration = duration;
    if (active) {
      _activationController.forward();
    } else {
      _activationController.reverse();
    }
  }

  @override
  void initState() {
    super.initState();
    final initial = widget.progressNotifier != null
        ? clampDouble(widget.progressNotifier!.value.progressPercentage, 0.0, 1.0)
        : _normalize(widget.value);
    _fractionNotifier = ValueNotifier<double>(initial);
    _activationController = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 100),
      value: 0.0,
    );
    widget.progressNotifier?.addListener(_onExternalProgress);
  }

  @override
  void didUpdateWidget(covariant ControllerProgressSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.progressNotifier != widget.progressNotifier) {
      oldWidget.progressNotifier?.removeListener(_onExternalProgress);
      widget.progressNotifier?.addListener(_onExternalProgress);
    }
    if (!_dragging) {
      final next = widget.progressNotifier != null
          ? clampDouble(
              widget.progressNotifier!.value.progressPercentage,
              0.0,
              1.0,
            )
          : _normalize(widget.value);
      _fractionNotifier.value = next;
    }
    if (oldWidget.onChanged != widget.onChanged && widget.onChanged == null) {
      _dragging = false;
      _hovered = false;
      _activationController.reverse();
    }
  }

  @override
  void dispose() {
    widget.progressNotifier?.removeListener(_onExternalProgress);
    _activationController.dispose();
    _fractionNotifier.dispose();
    super.dispose();
  }

  void _handleTapDown(TapDownDetails details, double width, TextDirection dir) {
    final onChanged = widget.onChanged;
    if (onChanged == null) return;
    final startValue = _denormalize(_fractionNotifier.value);
    final nextFraction = _fractionFromLocalDx(
      details.localPosition.dx,
      width,
      dir,
    );
    final nextValue = _denormalize(nextFraction);
    _fractionNotifier.value = nextFraction;
    widget.onChangeStart?.call(startValue);
    onChanged(nextValue);
    widget.onChangeEnd?.call(nextValue);
  }

  void _handleDragStart(
    DragStartDetails details,
    double width,
    TextDirection dir,
    Duration animDuration,
  ) {
    final onChanged = widget.onChanged;
    if (onChanged == null) return;
    final startValue = _denormalize(_fractionNotifier.value);
    final nextFraction = _fractionFromLocalDx(
      details.localPosition.dx,
      width,
      dir,
    );
    setState(() => _dragging = true);
    _syncActivation(animDuration);
    _fractionNotifier.value = nextFraction;
    widget.onChangeStart?.call(startValue);
    onChanged(_denormalize(nextFraction));
  }

  void _handleDragUpdate(
    DragUpdateDetails details,
    double width,
    TextDirection dir,
  ) {
    final onChanged = widget.onChanged;
    if (onChanged == null || !_dragging) return;
    final nextFraction = _fractionFromLocalDx(
      details.localPosition.dx,
      width,
      dir,
    );
    _fractionNotifier.value = nextFraction;
    onChanged(_denormalize(nextFraction));
  }

  void _handleDragEnd(Duration animDuration) {
    if (!_dragging) return;
    final endValue = _denormalize(_fractionNotifier.value);
    setState(() => _dragging = false);
    _syncActivation(animDuration);
    widget.onChangeEnd?.call(endValue);
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final style = SliderTheme.of(
      context,
    ).merge(const SliderThemeData(useThumbBall: false)).merge(widget.style);
    final direction = Directionality.of(context);
    final enabled = widget.onChanged != null;
    final states = <WidgetState>{
      if (!enabled) WidgetState.disabled,
      if (enabled && _hovered) WidgetState.hovered,
      if (enabled && _dragging) WidgetState.pressed,
    };

    final activeColor =
        style.activeColor?.resolve(states) ?? theme.accentColor.defaultBrushFor(theme.brightness);
    final inactiveColor =
        style.inactiveColor?.resolve(states) ??
        (enabled
            ? theme.resources.controlStrongFillColorDefault
            : theme.resources.controlStrongFillColorDisabled);
    final thumbColor = style.thumbColor?.resolve(states) ?? activeColor;
    final trackHeight =
        style.trackHeight?.resolve(states) ??
        ControllerProgressSlider.defaultTrackHeight;
    final thumbRadius =
        style.thumbRadius?.resolve(states) ??
        ControllerProgressSlider.defaultThumbRadius;
    final sliderHeight = math.max(trackHeight, thumbRadius * 2);
    final margin = style.margin ?? EdgeInsets.zero;
    final cursor = !enabled
        ? SystemMouseCursors.basic
        : (widget.mouseCursor == MouseCursor.defer
              ? SystemMouseCursors.click
              : widget.mouseCursor);
    final animDuration = theme.fastAnimationDuration;

    return Padding(
      padding: margin,
      child: MouseRegion(
        cursor: cursor,
        onEnter: enabled
            ? (_) {
                if (!_hovered) {
                  setState(() => _hovered = true);
                  _syncActivation(animDuration);
                }
              }
            : null,
        onExit: enabled
            ? (_) {
                if (_hovered) {
                  setState(() => _hovered = false);
                  _syncActivation(animDuration);
                }
              }
            : null,
        child: SizedBox(
          width: double.infinity,
          height: sliderHeight,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapDown: enabled
                ? (details) {
                    final width = _currentTrackBoxWidth();
                    if (width != null) {
                      _handleTapDown(details, width, direction);
                    }
                  }
                : null,
            onHorizontalDragStart: enabled
                ? (details) {
                    final width = _currentTrackBoxWidth();
                    if (width != null) {
                      _handleDragStart(details, width, direction, animDuration);
                    }
                  }
                : null,
            onHorizontalDragUpdate: enabled
                ? (details) {
                    final width = _currentTrackBoxWidth();
                    if (width != null) {
                      _handleDragUpdate(details, width, direction);
                    }
                  }
                : null,
            onHorizontalDragEnd: enabled
                ? (_) => _handleDragEnd(animDuration)
                : null,
            onHorizontalDragCancel: enabled
                ? () => _handleDragEnd(animDuration)
                : null,
            child: CustomPaint(
              key: _paintKey,
              painter: _ProgressBarPainter(
                fraction: _fractionNotifier,
                activation: _activationController,
                activeColor: activeColor,
                inactiveColor: inactiveColor,
                thumbColor: thumbColor,
                trackHeight: trackHeight,
                textDirection: direction,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _ProgressBarPainter extends CustomPainter {
  _ProgressBarPainter({
    required this.fraction,
    required this.activation,
    required this.activeColor,
    required this.inactiveColor,
    required this.thumbColor,
    required this.trackHeight,
    required this.textDirection,
  }) : super(repaint: Listenable.merge([fraction, activation]));

  final ValueListenable<double> fraction;
  final Animation<double> activation;
  final Color activeColor;
  final Color inactiveColor;
  final Color thumbColor;
  final double trackHeight;
  final TextDirection textDirection;

  @override
  void paint(Canvas canvas, Size size) {
    const pad = ControllerProgressSlider.trackSidePadding;
    const extraActive = ControllerProgressSlider.additionalActiveTrackHeight;
    final trackWidth = size.width - 2 * pad;
    if (trackWidth <= 0) return;

    final trackTop = (size.height - trackHeight) / 2;
    final trackBottom = trackTop + trackHeight;
    final trackLeft = pad;
    final trackRight = pad + trackWidth;

    final clamped = clampDouble(fraction.value, 0.0, 1.0);
    final visualPos = textDirection == TextDirection.rtl
        ? 1.0 - clamped
        : clamped;
    final thumbX = trackLeft + visualPos * trackWidth;
    final centerY = trackTop + trackHeight / 2;

    final trackRadius = Radius.circular(trackHeight / 2);
    final activeTrackRadius = Radius.circular((trackHeight + extraActive) / 2);
    final isLTR = textDirection == TextDirection.ltr;

    final leftPaint = Paint()..color = isLTR ? activeColor : inactiveColor;
    final rightPaint = Paint()..color = isLTR ? inactiveColor : activeColor;

    if (thumbX > trackLeft) {
      final leftTop = isLTR ? trackTop - extraActive / 2 : trackTop;
      final leftBottom = isLTR ? trackBottom + extraActive / 2 : trackBottom;
      final leftRadius = isLTR ? activeTrackRadius : trackRadius;
      canvas.drawRRect(
        RRect.fromLTRBAndCorners(
          trackLeft,
          leftTop,
          thumbX,
          leftBottom,
          topLeft: leftRadius,
          bottomLeft: leftRadius,
        ),
        leftPaint,
      );
    }

    if (thumbX < trackRight) {
      final rightTop = isLTR ? trackTop : trackTop - extraActive / 2;
      final rightBottom = isLTR ? trackBottom : trackBottom + extraActive / 2;
      final rightRadius = isLTR ? trackRadius : activeTrackRadius;
      canvas.drawRRect(
        RRect.fromLTRBAndCorners(
          thumbX,
          rightTop,
          trackRight,
          rightBottom,
          topRight: rightRadius,
          bottomRight: rightRadius,
        ),
        rightPaint,
      );
    }

    final activationValue = activation.value;
    if (activationValue > 0.0) {
      final thumbCenter = Offset(thumbX, centerY);
      canvas.drawLine(
        thumbCenter -
            const Offset(0, ControllerProgressSlider.thumbHalfHeight),
        thumbCenter +
            const Offset(0, ControllerProgressSlider.thumbHalfHeight),
        Paint()
          ..color = thumbColor.withValues(alpha: thumbColor.a * activationValue)
          ..style = PaintingStyle.stroke
          ..strokeJoin = StrokeJoin.round
          ..strokeCap = StrokeCap.round
          ..strokeWidth = ControllerProgressSlider.thumbStrokeWidth,
      );
    }
  }

  @override
  bool shouldRepaint(covariant _ProgressBarPainter oldDelegate) {
    return oldDelegate.fraction != fraction ||
        oldDelegate.activation != activation ||
        oldDelegate.activeColor != activeColor ||
        oldDelegate.inactiveColor != inactiveColor ||
        oldDelegate.thumbColor != thumbColor ||
        oldDelegate.trackHeight != trackHeight ||
        oldDelegate.textDirection != textDirection;
  }

  @override
  bool shouldRebuildSemantics(covariant _ProgressBarPainter oldDelegate) =>
      false;
}

class _ControllerProgressBarTimeLabels extends StatefulWidget {
  final ValueListenable<({double progressSeconds, double progressPercentage})>
  progressNotifier;
  final double duration;
  final TextStyle? style;

  const _ControllerProgressBarTimeLabels({
    required this.progressNotifier,
    required this.duration,
    required this.style,
  });

  @override
  State<_ControllerProgressBarTimeLabels> createState() =>
      _ControllerProgressBarTimeLabelsState();
}

class _ControllerProgressBarTimeLabelsState
    extends State<_ControllerProgressBarTimeLabels> {
  late int _elapsedSeconds;
  late int _remainingSeconds;

  void _syncFromNotifier() {
    final progressSeconds = widget.progressNotifier.value.progressSeconds;
    _elapsedSeconds = progressSeconds.floor();
    _remainingSeconds = (widget.duration - progressSeconds).floor();
  }

  void _onProgressChanged() {
    final progressSeconds = widget.progressNotifier.value.progressSeconds;
    final nextElapsed = progressSeconds.floor();
    final nextRemaining = (widget.duration - progressSeconds).floor();
    if (nextElapsed == _elapsedSeconds && nextRemaining == _remainingSeconds) {
      return;
    }
    setState(() {
      _elapsedSeconds = nextElapsed;
      _remainingSeconds = nextRemaining;
    });
  }

  @override
  void initState() {
    super.initState();
    _syncFromNotifier();
    widget.progressNotifier.addListener(_onProgressChanged);
  }

  @override
  void didUpdateWidget(covariant _ControllerProgressBarTimeLabels oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.progressNotifier != widget.progressNotifier) {
      oldWidget.progressNotifier.removeListener(_onProgressChanged);
      widget.progressNotifier.addListener(_onProgressChanged);
    }
    _syncFromNotifier();
  }

  @override
  void dispose() {
    widget.progressNotifier.removeListener(_onProgressChanged);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return RepaintBoundary(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          children: [
            Text(
              formatTime(_elapsedSeconds.toDouble()),
              style: widget.style,
            ),
            Text(
              '-${formatTime(_remainingSeconds.toDouble())}',
              style: widget.style,
            ),
          ],
        ),
      ),
    );
  }
}

/// Exposes slider accessibility semantics using integer-percent strings and
/// stable callback identities so 10 Hz progress updates only notify Android's
/// accessibility bridge when the announced percentage or enabled state changes.
class ProgressSliderSemantics extends StatefulWidget {
  final double sliderValue;
  final ValueListenable<({double progressSeconds, double progressPercentage})>?
  progressNotifier;
  final bool canAdjust;
  final PlaybackStatusState? seekStatus;
  final Widget child;

  const ProgressSliderSemantics({
    super.key,
    required this.sliderValue,
    this.progressNotifier,
    required this.canAdjust,
    required this.seekStatus,
    required this.child,
  });

  @override
  State<ProgressSliderSemantics> createState() =>
      _ProgressSliderSemanticsState();
}

class _ProgressSliderSemanticsState extends State<ProgressSliderSemantics> {
  late int _roundedPercent = _currentRoundedPercent();

  double _currentSliderValue() {
    final notifier = widget.progressNotifier;
    return notifier != null
        ? notifier.value.progressPercentage * 100
        : widget.sliderValue;
  }

  int _currentRoundedPercent() => _currentSliderValue().round().clamp(0, 100);

  void _onProgressChanged() {
    final next = _currentRoundedPercent();
    if (next == _roundedPercent) return;
    setState(() {
      _roundedPercent = next;
    });
  }

  @override
  void initState() {
    super.initState();
    widget.progressNotifier?.addListener(_onProgressChanged);
  }

  @override
  void didUpdateWidget(covariant ProgressSliderSemantics oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.progressNotifier != widget.progressNotifier) {
      oldWidget.progressNotifier?.removeListener(_onProgressChanged);
      widget.progressNotifier?.addListener(_onProgressChanged);
    }
    _roundedPercent = _currentRoundedPercent();
  }

  @override
  void dispose() {
    widget.progressNotifier?.removeListener(_onProgressChanged);
    super.dispose();
  }

  void _handleIncrease() {
    final status = widget.seekStatus;
    if (!widget.canAdjust || status == null) return;
    seek((_currentSliderValue() + 5).clamp(0.0, 100.0), status);
  }

  void _handleDecrease() {
    final status = widget.seekStatus;
    if (!widget.canAdjust || status == null) return;
    seek((_currentSliderValue() - 5).clamp(0.0, 100.0), status);
  }

  @override
  Widget build(BuildContext context) {
    final roundedPercent = _roundedPercent;
    return Semantics(
      slider: true,
      enabled: widget.canAdjust,
      value: '$roundedPercent%',
      increasedValue: '${(roundedPercent + 5).clamp(0, 100)}%',
      decreasedValue: '${(roundedPercent - 5).clamp(0, 100)}%',
      onIncrease: widget.canAdjust ? _handleIncrease : null,
      onDecrease: widget.canAdjust ? _handleDecrease : null,
      child: widget.child,
    );
  }
}
