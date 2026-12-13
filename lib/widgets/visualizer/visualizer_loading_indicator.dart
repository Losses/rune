import 'dart:async';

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

/// Fades [VisualizerLoadingIndicator] in after [showDelay] so fast frame
/// readiness never flashes the loading UI, then fades it out smoothly once
/// the first frame arrives and unmounts it completely after the fade finishes.
class VisualizerLoadingOverlay extends StatefulWidget {
  const VisualizerLoadingOverlay({
    super.key,
    required this.visible,
    required this.progress,
    this.duration = const Duration(milliseconds: 220),
    this.showDelay = const Duration(milliseconds: 250),
  });

  final bool visible;
  final ValueListenable<ShaderWarmupProgress> progress;
  final Duration duration;
  final Duration showDelay;

  @override
  State<VisualizerLoadingOverlay> createState() =>
      _VisualizerLoadingOverlayState();
}

class _VisualizerLoadingOverlayState extends State<VisualizerLoadingOverlay> {
  bool _mountedChild = false;
  bool _revealed = false;
  bool _pendingReveal = false;
  Timer? _showTimer;

  @override
  void initState() {
    super.initState();
    if (widget.visible) {
      if (widget.showDelay <= Duration.zero) {
        _mountedChild = true;
        _revealed = true;
      } else {
        _scheduleReveal();
      }
    }
  }

  @override
  void didUpdateWidget(covariant VisualizerLoadingOverlay oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.visible && !oldWidget.visible) {
      if (widget.showDelay <= Duration.zero) {
        _cancelShowTimer();
        _pendingReveal = false;
        _mountedChild = true;
        _revealed = true;
      } else if (!_revealed) {
        _scheduleReveal();
      }
    } else if (!widget.visible && oldWidget.visible) {
      _cancelShowTimer();
      if (_pendingReveal) {
        _pendingReveal = false;
        _mountedChild = false;
      }
      if (_revealed) {
        _revealed = false;
      }
    }
  }

  void _scheduleReveal() {
    _cancelShowTimer();
    _showTimer = Timer(widget.showDelay, () {
      _showTimer = null;
      if (!mounted || !widget.visible) return;
      setState(() {
        _mountedChild = true;
        _pendingReveal = true;
      });
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        if (!widget.visible || !_mountedChild) {
          _pendingReveal = false;
          return;
        }
        setState(() {
          _pendingReveal = false;
          _revealed = true;
        });
      });
    });
  }

  void _cancelShowTimer() {
    _showTimer?.cancel();
    _showTimer = null;
  }

  @override
  void dispose() {
    _cancelShowTimer();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!_mountedChild) return const SizedBox.shrink();
    return IgnorePointer(
      ignoring: !_revealed,
      child: AnimatedOpacity(
        opacity: _revealed ? 1.0 : 0.0,
        duration: widget.duration,
        curve: Curves.easeOut,
        onEnd: () {
          if (!_revealed && !_pendingReveal && mounted && _mountedChild) {
            setState(() {
              _mountedChild = false;
            });
          }
        },
        child: ColoredBox(
          color: Colors.black,
          child: VisualizerLoadingIndicator(
            progress: widget.progress,
            active: widget.visible && (_revealed || _pendingReveal),
          ),
        ),
      ),
    );
  }
}
