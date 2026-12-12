import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../../l10n/app_localizations.dart';
import 'engine/windows_shader_warmup_process.dart';

/// Restrained Fluent/Zune-minimalist loading indicator displayed on the
/// visualizer surface while GPU shaders compile before the first frame arrives.
///
/// Reuses Rune's bundled `assets/linux-tray-light.svg` gear mark with a calm
/// linear rotation that automatically stops when reduced motion is enabled.
class VisualizerLoadingIndicator extends StatefulWidget {
  const VisualizerLoadingIndicator({
    super.key,
    required this.progress,
    this.active = true,
  });

  /// Live shader warmup progress notifier (e.g. from the Windows helper
  /// process); when `running` and `total > 0`, the caption includes counts.
  final ValueListenable<ShaderWarmupProgress> progress;

  /// Whether the gear rotation should run (false while fading out).
  final bool active;

  static const String gearAsset = 'assets/linux-tray-light.svg';
  static const Duration rotationDuration = Duration(milliseconds: 3500);

  @override
  State<VisualizerLoadingIndicator> createState() =>
      _VisualizerLoadingIndicatorState();
}

class _VisualizerLoadingIndicatorState extends State<VisualizerLoadingIndicator>
    with SingleTickerProviderStateMixin {
  late final AnimationController _controller;
  bool _disableAnimations = false;
  bool _startScheduled = false;

  @override
  void initState() {
    super.initState();
    _controller = AnimationController(
      vsync: this,
      duration: VisualizerLoadingIndicator.rotationDuration,
    );
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _disableAnimations = MediaQuery.disableAnimationsOf(context);
    _syncAnimation();
  }

  @override
  void didUpdateWidget(covariant VisualizerLoadingIndicator oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.active != widget.active) {
      _syncAnimation();
    }
  }

  void _syncAnimation() {
    if (_disableAnimations || !widget.active) {
      if (_controller.isAnimating) {
        _controller.stop();
      }
      if (_disableAnimations) {
        _controller.value = 0.0;
      }
      return;
    }

    if (_controller.isAnimating || _startScheduled) return;
    _startScheduled = true;
    // Defer starting the repeating ticker until after the current frame so
    // mounting inside a LayoutBuilder never starts a Ticker during layout.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _startScheduled = false;
      if (!mounted || _disableAnimations || !widget.active) return;
      if (!_controller.isAnimating) {
        _controller.repeat();
      }
    });
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  String _captionFor(BuildContext context, ShaderWarmupProgress state) {
    final l10n = AppLocalizations.of(context);
    if (state.running && state.hasCounts) {
      return l10n?.visualizerPreparingProgress(state.completed, state.total) ??
          'Preparing visualizer (${state.completed}/${state.total})...';
    }
    return l10n?.visualizerPreparing ?? 'Preparing visualizer...';
  }

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final iconColor = Colors.white.withValues(alpha: 0.72);
    final captionColor = Colors.white.withValues(alpha: 0.62);
    final captionStyle = (theme.typography.caption ?? const TextStyle())
        .copyWith(color: captionColor);

    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          RotationTransition(
            turns: _controller,
            child: SvgPicture.asset(
              VisualizerLoadingIndicator.gearAsset,
              width: 32,
              height: 32,
              colorFilter: ColorFilter.mode(iconColor, BlendMode.srcIn),
            ),
          ),
          const SizedBox(height: 12),
          ValueListenableBuilder<ShaderWarmupProgress>(
            valueListenable: widget.progress,
            builder: (context, state, _) {
              return Text(
                _captionFor(context, state),
                style: captionStyle,
                textAlign: TextAlign.center,
              );
            },
          ),
        ],
      ),
    );
  }
}

/// Fades [VisualizerLoadingIndicator] out smoothly once the first frame
/// arrives and unmounts it completely after the fade finishes.
class VisualizerLoadingOverlay extends StatefulWidget {
  const VisualizerLoadingOverlay({
    super.key,
    required this.visible,
    required this.progress,
    this.duration = const Duration(milliseconds: 220),
  });

  final bool visible;
  final ValueListenable<ShaderWarmupProgress> progress;
  final Duration duration;

  @override
  State<VisualizerLoadingOverlay> createState() =>
      _VisualizerLoadingOverlayState();
}

class _VisualizerLoadingOverlayState extends State<VisualizerLoadingOverlay> {
  late bool _mountedChild = widget.visible;

  @override
  void didUpdateWidget(covariant VisualizerLoadingOverlay oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.visible && !_mountedChild) {
      _mountedChild = true;
    }
  }

  @override
  Widget build(BuildContext context) {
    if (!_mountedChild) return const SizedBox.shrink();
    return IgnorePointer(
      ignoring: !widget.visible,
      child: AnimatedOpacity(
        opacity: widget.visible ? 1.0 : 0.0,
        duration: widget.duration,
        curve: Curves.easeOut,
        onEnd: () {
          if (!widget.visible && mounted && _mountedChild) {
            setState(() {
              _mountedChild = false;
            });
          }
        },
        child: ColoredBox(
          color: Colors.black,
          child: VisualizerLoadingIndicator(
            progress: widget.progress,
            active: widget.visible,
          ),
        ),
      ),
    );
  }
}
