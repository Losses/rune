import 'dart:async';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';

import '../../l10n/app_localizations.dart';

/// Minimal Fluent-styled foreground shader warmup progress overlay shown on
/// first visualizer open while shaders compile into the persistent disk cache.
///
/// Applies intra-step asymptotic smoothing so the progress bar stays responsive
/// during heavy shader compiles, displays numeric percentage and optional `~Ns`
/// ETA using existing l10n copy, and fades out cleanly once warmup completes.
class VisualizerWarmupOverlay extends StatefulWidget {
  const VisualizerWarmupOverlay({
    super.key,
    required this.progress,
    this.fadeDuration = const Duration(milliseconds: 220),
  });

  /// Latest native warmup progress snapshot, or `null` when warmup has not run.
  final RuneGlWarmupProgress? progress;

  /// Fade-out duration once warmup completes.
  final Duration fadeDuration;

  @override
  State<VisualizerWarmupOverlay> createState() =>
      _VisualizerWarmupOverlayState();
}

class _VisualizerWarmupOverlayState extends State<VisualizerWarmupOverlay>
    with SingleTickerProviderStateMixin {
  late final Ticker _ticker;
  Duration? _lastTick;
  bool _mountedChild = false;
  bool _visible = false;
  bool _disableAnimations = false;
  double _displayProgress = 0.0;

  bool get _isWarmingUp {
    final p = widget.progress;
    return p != null && p.active && !p.isComplete;
  }

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_onTick);
    _syncFromWidget(initial: true);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _disableAnimations = MediaQuery.disableAnimationsOf(context);
    _syncTicker();
  }

  @override
  void didUpdateWidget(covariant VisualizerWarmupOverlay oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.progress != widget.progress) {
      _syncFromWidget(initial: false);
    }
  }

  void _syncFromWidget({required bool initial}) {
    final p = widget.progress;
    if (p == null) {
      if (!initial && _visible) {
        _visible = false;
      }
      _syncTicker();
      return;
    }

    if (p.active && !p.isComplete) {
      _mountedChild = true;
      _visible = true;
      if (_disableAnimations || p.progress > _displayProgress) {
        _displayProgress = math.max(_displayProgress, p.progress);
      }
    } else if (_mountedChild) {
      _displayProgress = 1.0;
      _visible = false;
    }
    _syncTicker();
  }

  void _syncTicker() {
    final shouldTick = _isWarmingUp && !_disableAnimations;
    if (shouldTick && !_ticker.isActive) {
      _lastTick = null;
      unawaited(_ticker.start());
    } else if (!shouldTick && _ticker.isActive) {
      _ticker.stop();
      _lastTick = null;
    }
  }

  void _onTick(Duration elapsed) {
    final p = widget.progress;
    if (p == null || !p.active || p.isComplete) {
      _ticker.stop();
      return;
    }

    final prev = _lastTick;
    _lastTick = elapsed;
    if (prev == null) return;

    final dtSeconds = (elapsed - prev).inMicroseconds / 1000000.0;
    if (dtSeconds <= 0.0) return;

    final totalSteps = math.max(p.totalSteps, 1);
    final stepBudget = 1.0 / totalSteps;
    final ceiling = math.min(p.progress + stepBudget * 0.85, 0.99);
    final target = math.max(p.progress, ceiling);

    // Move faster when catching up to confirmed progress, slower when
    // asymptotically creeping within the current step.
    final tau = _displayProgress < p.progress ? 0.18 : 1.8;
    final alpha = 1.0 - math.exp(-dtSeconds / tau);
    final next = _displayProgress + (target - _displayProgress) * alpha;
    if ((next - _displayProgress).abs() >= 0.0005) {
      setState(() {
        _displayProgress = next.clamp(_displayProgress, 0.99);
      });
    }
  }

  @override
  void dispose() {
    _ticker.stop();
    _ticker.dispose();
    super.dispose();
  }

  String _formatStatusText(RuneGlWarmupProgress? progress) {
    final pct = (_displayProgress * 100.0).round().clamp(0, 100);
    final eta = progress?.etaSeconds;
    if (eta != null && eta >= 1.0 && progress != null && !progress.isComplete) {
      return '$pct%  ~${eta.ceil()}s';
    }
    return '$pct%';
  }

  @override
  Widget build(BuildContext context) {
    if (!_mountedChild) return const SizedBox.shrink();

    final theme = FluentTheme.of(context);
    final l10n = AppLocalizations.of(context);
    final captionColor = Colors.white.withValues(alpha: 0.72);
    final metricColor = Colors.white.withValues(alpha: 0.56);
    final captionStyle = (theme.typography.caption ?? const TextStyle())
        .copyWith(color: captionColor);
    final metricStyle = (theme.typography.caption ?? const TextStyle())
        .copyWith(
          color: metricColor,
          fontFeatures: const [FontFeature.tabularFigures()],
        );

    return IgnorePointer(
      ignoring: !_visible,
      child: AnimatedOpacity(
        opacity: _visible ? 1.0 : 0.0,
        duration: widget.fadeDuration,
        curve: Curves.easeOut,
        onEnd: () {
          if (!_visible && mounted && _mountedChild) {
            setState(() {
              _mountedChild = false;
            });
          }
        },
        child: ColoredBox(
          color: Colors.black,
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 260),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    l10n?.visualizerPreparing ?? 'Preparing visualizer...',
                    style: captionStyle,
                    textAlign: TextAlign.center,
                  ),
                  const SizedBox(height: 12),
                  ProgressBar(
                    value: (_displayProgress * 100.0).clamp(0.0, 100.0),
                  ),
                  const SizedBox(height: 8),
                  Text(
                    _formatStatusText(widget.progress),
                    style: metricStyle,
                    textAlign: TextAlign.center,
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
