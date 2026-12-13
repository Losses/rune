import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../bindings/bindings.dart';
import '../../utils/asset_helper.dart';
import '../../utils/settings_manager.dart';
import '../../utils/api/sfx_play.dart';
import '../../constants/configurations.dart';
import '../../utils/rune_log.dart';

import 'branding_animation_implementation.dart';
import 'branding_assets.dart';
import 'branding_timeline_controller.dart';

class BrandingAnimation extends StatefulWidget {
  const BrandingAnimation({
    super.key,
    this.onMainMount,
    this.onMainReveal,
    this.onCompleted,
  });

  /// Called when the hidden main app tree should be mounted just before the
  /// reveal handoff (3200ms).
  final VoidCallback? onMainMount;

  /// Called when the main app [ScaleFadeContainer] reveal should begin
  /// (3850ms).
  final VoidCallback? onMainReveal;

  /// Called once the entrance animation has played to completion.
  ///
  /// The branding animation is a one-shot startup overlay; the host uses this
  /// to remove it from the widget tree instead of keeping an invisible layer
  /// that still schedules frames.
  final VoidCallback? onCompleted;

  @override
  State<BrandingAnimation> createState() => _BrandingAnimationState();
}

/// The startup sound until one is chosen. iOS starts without one, since the
/// sound would stop the audio of other apps every time Rune opens.
String get defaultStartUpSfx =>
    defaultTargetPlatform == TargetPlatform.iOS ? 'mute' : 'tech';

/// The asset of the startup sound that [config] names, or null for none.
String? startUpSfxAsset(String? config) {
  switch (config ?? defaultStartUpSfx) {
    case 'mute':
      return null;
    case 'fantasy':
      return 'assets/startup_0.ogg';
    default:
      return 'assets/startup_1.ogg';
  }
}

Future<String?> getStartUpSfxPath() async {
  final config = await SettingsManager().getValue<String?>(kBandingSfxKey);
  return startUpSfxAsset(config);
}

class _BrandingAnimationState extends State<BrandingAnimation>
    with SingleTickerProviderStateMixin {
  late final BrandingTimelineController _timeline;
  BrandingBakedAssets? _assets;

  bool _started = false;
  bool _disposed = false;

  // Define the size of the safe area
  static const double safeAreaSize = 400.0;
  static const double marginRatio = 0.12; // 12% margin ratio
  static const double designWidth = 1280.0;
  static const double designHeight = 720.0;

  @override
  void initState() {
    super.initState();

    _timeline = BrandingTimelineController(
      vsync: this,
      onMainMount: () {
        if (mounted) {
          widget.onMainMount?.call();
        }
      },
      onMainReveal: () {
        if (mounted) {
          widget.onMainReveal?.call();
        }
      },
      onCompleted: () {
        if (mounted) {
          widget.onCompleted?.call();
        }
      },
    );
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) {
      return;
    }
    _started = true;

    final theme = FluentTheme.of(context);
    final media = MediaQuery.maybeOf(context);
    final dpr = media?.devicePixelRatio ?? 1.0;
    final viewSize = media?.size ?? const Size(designWidth, designHeight);
    final initialScale = _calculateOptimalScale(
      BoxConstraints.tight(viewSize),
    );

    _timeline.start(withAudio: true);
    _bakeAssets(
      accentColor: theme.accentColor,
      inactiveColor: theme.inactiveColor,
      rasterScale: initialScale * dpr,
    );
    _startAudioAndTimeline();
  }

  @override
  void dispose() {
    _disposed = true;
    _timeline.dispose();
    _assets?.dispose();
    _assets = null;
    super.dispose();
  }

  Future<void> _bakeAssets({
    required Color accentColor,
    required Color inactiveColor,
    required double rasterScale,
  }) async {
    try {
      final baked = await BrandingBakedAssets.bake(
        accentColor: accentColor,
        inactiveColor: inactiveColor,
        rasterScale: rasterScale,
      );
      if (_disposed || !mounted) {
        baked.dispose();
        return;
      }
      setState(() {
        _assets?.dispose();
        _assets = baked;
      });
    } catch (error) {
      warn$('Could not pre-bake branding animation assets: $error');
    }
  }

  /// A sound that cannot be loaded must not keep the animation, and
  /// with it [BrandingAnimation.onCompleted], from running.
  Future<void> _startAudioAndTimeline() async {
    String? sfxPath;
    try {
      sfxPath = await getStartUpSfxPath();
    } catch (error) {
      warn$('Could not read startup sound setting: $error');
    }

    if (_disposed || !mounted) {
      return;
    }

    if (sfxPath == null) {
      _timeline.fallbackToLocalClock();
      return;
    }

    final seqId = BrandingTimelineController.allocateSeqId();
    _timeline.attachAudio(
      seqId: seqId,
      clockStream: SfxPlaybackClock.rustSignalStream,
    );

    try {
      final audioFile = await AssetHelper.instance.getAudioFileFromAssets(
        sfxPath,
      );
      if (_disposed || !mounted) {
        return;
      }
      sfxPlay(audioFile.path, seqId: seqId);
    } catch (error) {
      warn$('Could not play the startup sound: $error');
      _timeline.fallbackToLocalClock();
    }
  }

  double _calculateOptimalScale(BoxConstraints constraints) {
    final double screenWidth = constraints.maxWidth;
    final double screenHeight = constraints.maxHeight;

    // Calculate margin
    final double margin = min(screenWidth, screenHeight) * marginRatio;

    // Minimum size required for the safe area considering margins
    final double minRequiredWidth = safeAreaSize + (margin * 2);
    final double minRequiredHeight = safeAreaSize + (margin * 2);

    // Calculate the minimum scale based on the safe area
    final double safeScaleX = screenWidth / minRequiredWidth;
    final double safeScaleY = screenHeight / minRequiredHeight;
    final double safeScale = min(safeScaleX, safeScaleY);

    // Calculate the scale based on the original design dimensions
    final double designScaleX = screenWidth / designWidth;
    final double designScaleY = screenHeight / designHeight;
    final double designScale = min(designScaleX, designScaleY);

    // Return the larger of the two scales to ensure the safe area is not too small
    return min(1, max(safeScale, designScale));
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final scale = _calculateOptimalScale(constraints);

        return BrandingAnimationImplementation(
          timeline: _timeline,
          assets: _assets,
          scale: scale,
        );
      },
    );
  }
}
