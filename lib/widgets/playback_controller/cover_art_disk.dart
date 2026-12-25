import 'dart:math';

import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../bindings/bindings.dart';
import '../../utils/ax_shadow.dart';
import '../../utils/format_time.dart';
import '../../utils/kept_clear.dart';
import '../../utils/api/play_next.dart';
import '../../utils/api/play_previous.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../widgets/ax_pressure.dart';
import '../../widgets/tile/cover_art.dart';
import '../../widgets/navigation_bar/utils/activate_link_action.dart';
import '../../screens/cover_wall/widgets/small_screen_playing_track_command_bar_container.dart';
import '../../providers/status.dart';
import '../../providers/responsive_providers.dart';

import './constants/playback_controller_height.dart';
import './static_menu_flyout.dart';

import 'cover_wall_button.dart';

double _lerpDouble(double a, double b, double t) {
  return a * (1.0 - t) + b * t;
}

enum DragDirection { up, right, down, left }

class CoverArtDisk extends StatefulWidget {
  const CoverArtDisk({super.key});

  @override
  CoverArtDiskState createState() => CoverArtDiskState();
}

class CoverArtDiskState extends State<CoverArtDisk>
    with SingleTickerProviderStateMixin, WidgetsBindingObserver {
  final FocusNode _focusNode = FocusNode(debugLabel: 'Cover Art Disk');
  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();

  late final Ticker _ticker;
  final ValueNotifier<({double rotation, double offsetX, double offsetY})>
  _motion = ValueNotifier((rotation: 0.0, offsetX: 0.0, offsetY: 0.0));

  // Current actual rotation angle
  double _currentRotation = 0.0;
  // Target rotation angle
  double _targetRotation = 0.0;
  // Last update timestamp from the ticker's monotonic clock
  Duration? _lastUpdateTime;
  bool _appPaused = false;
  bool _tickerEnabled = true;
  PlaybackStatusProvider? _statusProvider;
  bool _isPlaying = false;
  static const Duration _minTickInterval = Duration(milliseconds: 33);

  static bool _isBackgroundState(AppLifecycleState? state) {
    return state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.detached;
  }

  // Animation configuration
  static const double rotationsPerSecond = 0.04; // Rotations per second
  static const double radiansPerSecond =
      rotationsPerSecond * 2 * pi; // Radians per second
  static const double lerpFactor =
      0.04; // Angle interpolation factor, controls smoothness

  bool _isHovered = false;
  bool _isFocused = false;

  String? _currentPath;
  String? _pendingPath;
  bool _isSwitching = false;
  bool _pathSwitchScheduled = false;

  static const Duration switchDuration = Duration(milliseconds: 300);

  void _handleFocusHighlight(bool value) {
    setState(() {
      _isFocused = value;
    });
  }

  void _handleHoverHighlight(bool value) {
    setState(() {
      _isHovered = value;
    });
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _appPaused = _isBackgroundState(WidgetsBinding.instance.lifecycleState);
    _ticker = createTicker(_onTick);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    final paused = _isBackgroundState(state);
    if (paused == _appPaused) return;
    _appPaused = paused;
    if (paused) {
      if (_ticker.isTicking) {
        _ticker.stop();
      }
      _lastUpdateTime = null;
    } else if (mounted) {
      setState(() {});
    }
  }

  // Interpolate between two angles
  double _lerpAngle(double current, double target, double t) {
    // Calculate the shortest path
    double diff = (target - current) % (2 * pi);
    if (diff > pi) {
      diff -= 2 * pi;
    } else if (diff < -pi) {
      diff += 2 * pi;
    }

    return current + diff * t;
  }

  // Below these the disk is where it goes: it stops moving until the music
  // plays, a drag starts, or where it goes changes.
  static const double _restAngle = 1e-3;
  static const double _restOffset = 0.1;

  double _angleDistance(double current, double target) {
    double diff = (target - current) % (2 * pi);
    if (diff > pi) diff -= 2 * pi;
    return diff.abs();
  }

  bool _atRest(bool playing) {
    return !playing &&
        !_isDragging &&
        _angleDistance(_currentRotation, _targetRotation) < _restAngle &&
        (_finalOffsetX - (0 - _baseOffsetX + _targetDragOffsetX)).abs() <
            _restOffset &&
        (_finalOffsetY - (0 - _baseOffsetY + _targetDragOffsetY)).abs() <
            _restOffset;
  }

  void _onTick(Duration now) {
    if (_lastUpdateTime != null) {
      final diff = now - _lastUpdateTime!;
      if (diff < _minTickInterval) {
        return;
      }

      final playing = _isPlaying;
      final elapsed = diff.inMicroseconds / Duration.microsecondsPerSecond;

      if (playing) {
        // Update target angle
        _targetRotation += radiansPerSecond * elapsed;
        _targetRotation %= (2 * pi);
      }

      if (_atRest(playing)) {
        // The ticker restarts from build, which every change that moves the
        // disk goes through.
        _currentRotation = _targetRotation;
        _finalOffsetX = 0 - _baseOffsetX + _targetDragOffsetX;
        _finalOffsetY = 0 - _baseOffsetY + _targetDragOffsetY;
        _motion.value = (
          rotation: _currentRotation,
          offsetX: _finalOffsetX,
          offsetY: _finalOffsetY,
        );
        _ticker.stop();
        _lastUpdateTime = null;
        return;
      }

      // Scale per-60Hz lerp factors by elapsed time so throttling preserves motion speed
      final frameScale = (elapsed * 60.0).clamp(0.0, 6.0);
      final rotationT = 1.0 - pow(1.0 - lerpFactor, frameScale).toDouble();
      final offsetT = 1.0 - pow(1.0 - dragLerpFactor, frameScale).toDouble();

      // Use lerp to smoothly transition to the target angle and offset
      _currentRotation = _lerpAngle(
        _currentRotation,
        _targetRotation,
        rotationT,
      );

      _finalOffsetX = _lerpDouble(
        _finalOffsetX,
        0 - _baseOffsetX + _targetDragOffsetX,
        offsetT,
      );
      _finalOffsetY = _lerpDouble(
        _finalOffsetY,
        0 - _baseOffsetY + _targetDragOffsetY,
        offsetT,
      );
      _motion.value = (
        rotation: _currentRotation,
        offsetX: _finalOffsetX,
        offsetY: _finalOffsetY,
      );
    }
    _lastUpdateTime = now;
  }

  Future<void> _handlePathChange(
    String? newPath,
    Duration duration,
  ) async {
    _pathSwitchScheduled = false;
    if (_currentPath == newPath || _isSwitching) return;

    if (!mounted) return;

    setState(() {
      _isSwitching = true;
    });

    await Future.delayed(duration);

    if (!mounted) return;

    setState(() {
      _currentPath = newPath;
    });

    await Future.delayed(duration);

    if (!mounted) return;

    setState(() {
      _isSwitching = false;
    });
  }

  void _syncTicker() {
    final shouldTick =
        !_appPaused &&
        _tickerEnabled &&
        (!_atRest(_isPlaying) || _isSwitching);
    if (shouldTick && !_ticker.isTicking) {
      _ticker.start();
    } else if (!shouldTick && _ticker.isTicking) {
      _ticker.stop();
      _lastUpdateTime = null;
    }
  }

  void _handlePlaybackStatusChanged() {
    final provider = _statusProvider;
    if (provider == null) return;
    final playing = provider.playbackStatus.state == PlaybackState.playing;
    if (playing == _isPlaying) return;
    _isPlaying = playing;
    _syncTicker();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _statusProvider?.removeListener(_handlePlaybackStatusChanged);
    _statusProvider = null;
    _ticker.dispose();
    _motion.dispose();
    _focusNode.dispose();
    _contextController.dispose();
    super.dispose();
  }

  double _baseOffsetX = 0.0;
  double _baseOffsetY = 0.0;

  bool _isDragging = false;
  double _targetDragOffsetX = 0.0;
  double _targetDragOffsetY = 0.0;

  Offset? _startPosition;
  Offset? _startLocalPosition;
  static const double _dragThreshold = 10.0;
  static const double dragLerpFactor = 0.15;

  double _finalOffsetX = 0.0;
  double _finalOffsetY = 0.0;
  Size? _viewportSize;
  double? _pixelRatio;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final statusProvider = Provider.of<PlaybackStatusProvider>(
      context,
      listen: false,
    );
    if (!identical(_statusProvider, statusProvider)) {
      _statusProvider?.removeListener(_handlePlaybackStatusChanged);
      _statusProvider = statusProvider;
      _statusProvider!.addListener(_handlePlaybackStatusChanged);
    }
    _isPlaying = _statusProvider!.playbackStatus.state == PlaybackState.playing;
    _tickerEnabled = TickerMode.valuesOf(context).enabled;
    final size = MediaQuery.sizeOf(context);
    final ratio = MediaQuery.devicePixelRatioOf(context);
    if (_viewportSize != null &&
        (size != _viewportSize || ratio != _pixelRatio)) {
      _startPosition = null;
      _startLocalPosition = null;
      _isDragging = false;
      _targetDragOffsetX = 0;
      _targetDragOffsetY = 0;
      _finalOffsetX = 0;
      _finalOffsetY = 0;
      _motion.value = (
        rotation: _currentRotation,
        offsetX: _finalOffsetX,
        offsetY: _finalOffsetY,
      );
    }
    _viewportSize = size;
    _pixelRatio = ratio;
    _syncTicker();
  }

  _onPressed() {
    showCoverArtWall();
  }

  void _onSwitch(DragDirection direction) {
    if (direction == DragDirection.right || direction == DragDirection.up) {
      playPrevious();
    } else {
      playNext();
    }
  }

  void _handlePointerDown(PointerDownEvent event) {
    _pointerDownButton = event.buttons;
    _startPosition = event.position;
    final box = (context.findRenderObject() as RenderBox).parent as RenderBox;
    _startLocalPosition = box.globalToLocal(event.position);
    _targetDragOffsetX = 0;
    _targetDragOffsetY = 0;
    _isDragging = false;
  }

  void _handlePointerMove(PointerMoveEvent event) {
    if (_startPosition == null) return;

    final delta = _startPosition! - event.position;

    // If dragging hasn't started yet, check if it exceeds the threshold
    if (!_isDragging && delta.distance > _dragThreshold) {
      _isDragging = true;
    }

    if (_isDragging) {
      final box = (context.findRenderObject() as RenderBox).parent as RenderBox;
      final localDelta =
          _startLocalPosition! - box.globalToLocal(event.position);
      setState(() {
        final isCar = Provider.of<ResponsiveProvider>(
          context,
          listen: false,
        ).smallerOrEqualTo(DeviceType.car, false);

        if (isCar) {
          _targetDragOffsetX = 0;
          _targetDragOffsetY = localDelta.dy;
        } else {
          _targetDragOffsetX = localDelta.dx;
          _targetDragOffsetY = 0;
        }
      });
    }
  }

  void _handlePointerUp(PointerUpEvent event) {
    if (_startPosition == null) return;
    if (_isDragging) {
      // Check if the switch is triggered
      final mediaSize = MediaQuery.sizeOf(context);
      final size = min(mediaSize.height, mediaSize.width);

      if ((_finalOffsetX * _finalOffsetX + _finalOffsetY * _finalOffsetY) >
          (size / 4) * (size / 4)) {
        final isCar = Provider.of<ResponsiveProvider>(
          context,
          listen: false,
        ).smallerOrEqualTo(DeviceType.car, false);

        if (isCar) {
          _onSwitch(
            _targetDragOffsetY > 0 ? DragDirection.up : DragDirection.down,
          );
        } else {
          _onSwitch(
            _targetDragOffsetX > 0 ? DragDirection.left : DragDirection.right,
          );
        }
      }

      setState(() {
        _isDragging = false;
        _targetDragOffsetX = 0;
        _targetDragOffsetY = 0;
      });
    } else if (_pointerDownButton == kPrimaryButton) {
      showCoverArtWall();
    } else if (_pointerDownButton == kSecondaryButton) {
      _showContextMenu(event);
    }
    _startPosition = null;
    _startLocalPosition = null;
  }

  _showContextMenu(PointerUpEvent event) {
    // This calculates the position of the flyout according to the parent navigator
    final targetContext = _contextAttachKey.currentContext;
    if (targetContext == null) return;
    final box = targetContext.findRenderObject() as RenderBox;
    final position = box.localToGlobal(
      event.localPosition,
      ancestor: Navigator.of(context).context.findRenderObject(),
    );

    _contextController.showFlyout(
      position: position,
      builder: (context) {
        return StaticFlyoutContent(
          child: SmallScreenPlayingTrackCommandBarContainer(shadows: const []),
        );
      },
    );
  }

  int _pointerDownButton = 0;

  @override
  Widget build(BuildContext context) {
    final statusData = context
        .select<
          PlaybackStatusProvider,
          ({
            String? coverArtPath,
            bool notReady,
            bool playing,
            String album,
            String artist,
            double duration,
          })
        >((provider) {
          final status = provider.playbackStatus;
          return (
            coverArtPath: status.coverArtPath,
            notReady: provider.notReady,
            playing: status.state == PlaybackState.playing,
            album: status.album ?? "",
            artist: status.artist ?? "",
            duration: status.duration,
          );
        });
    final notReady = statusData.notReady;
    final isCar = context.select<ResponsiveProvider, bool>(
      (r) => r.smallerOrEqualTo(DeviceType.car, false),
    );
    final screen = context.select<ScreenSizeProvider, Size>(
      (s) => s.screenSize,
    );

    final theme = FluentTheme.of(context);
    final size = min(screen.height, screen.width);

    final isWatch = smallerThanWatch(screen);

    if (_currentPath != statusData.coverArtPath &&
        !_isSwitching &&
        (!_pathSwitchScheduled || _pendingPath != statusData.coverArtPath)) {
      final nextPath = statusData.coverArtPath;
      final duration = theme.fastAnimationDuration;
      _pendingPath = nextPath;
      _pathSwitchScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        _handlePathChange(_pendingPath, duration);
      });
    }

    if (isWatch) {
      if (_ticker.isTicking) {
        _ticker.stop();
        _lastUpdateTime = null;
      }
      return Container();
    }

    _baseOffsetY = isCar
        ? 0.0
        : notReady || _isSwitching
        ? size * 1.2
        : max(size / 5 * 3, size - playbackControllerHeight + 8);

    _baseOffsetX = !isCar
        ? 0.0
        : notReady || _isSwitching
        ? screen.height / 2 + size * 1.2
        : (screen.height / 2) + screen.height / 6;

    _isPlaying = statusData.playing;
    _tickerEnabled = TickerMode.valuesOf(context).enabled;
    _syncTicker();

    Color borderColor;
    List<BoxShadow>? boxShadow;

    if (_isFocused) {
      borderColor = theme.accentColor;
      boxShadow = [
        BoxShadow(
          color: theme.accentColor.withValues(alpha: 0.5),
          blurRadius: 10,
          spreadRadius: 2,
        ),
      ];
    } else if (_isHovered) {
      borderColor = theme.resources.controlStrokeColorDefault;
    } else {
      borderColor = theme.resources.controlStrokeColorSecondary;
    }

    final keptClear = context.keptClear;
    final animatedBorder = AnimatedContainer(
      duration: theme.fastAnimationDuration,
      width: double.infinity,
      height: double.infinity,
      decoration: BoxDecoration(
        border: Border.all(color: borderColor, width: 5),
        borderRadius: BorderRadius.circular(512),
        boxShadow: _isFocused ? boxShadow : null,
      ),
      child: ClipOval(
        child: CoverArt(
          size: size,
          path: _currentPath,
          hint: (
            statusData.album,
            statusData.artist,
            'Total Time ${formatTime(statusData.duration)}',
          ),
        ),
      ),
    );

    final diskChild = Listener(
      onPointerDown: _handlePointerDown,
      onPointerMove: _handlePointerMove,
      onPointerUp: _handlePointerUp,
      onPointerCancel: (_) {
        _startPosition = null;
        _startLocalPosition = null;
        setState(() {
          _isDragging = false;
          _targetDragOffsetX = 0;
          _targetDragOffsetY = 0;
        });
      },
      child: FlyoutTarget(
        key: _contextAttachKey,
        controller: _contextController.controller,
        child: FocusableActionDetector(
          focusNode: _focusNode,
          onShowFocusHighlight: _handleFocusHighlight,
          onShowHoverHighlight: _handleHoverHighlight,
          actions: {ActivateIntent: ActivateLinkAction(context, _onPressed)},
          child: SizedBox(
            width: size,
            height: size,
            child: AspectRatio(
              aspectRatio: 1,
              child: AxPressure(
                child: _currentPath == null
                    ? ClipOval(
                        child: DecoratedBox(
                          decoration: BoxDecoration(
                            gradient: RadialGradient(
                              colors: [
                                theme.resources.controlFillColorDefault
                                    .withValues(alpha: 0.35),
                                theme.resources.controlFillColorSecondary
                                    .withValues(alpha: 0.15),
                              ],
                            ),
                          ),
                          child: animatedBorder,
                        ),
                      )
                    : animatedBorder,
              ),
            ),
          ),
        ),
      ),
    );

    final shadowLayer = RepaintBoundary(
      child: IgnorePointer(
        child: Container(
          width: size,
          height: size,
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(512),
            boxShadow: axShadow(10),
          ),
        ),
      ),
    );

    return Positioned(
      // In the car layouts the disk peeks in from the right edge, clear of a
      // notch there. Elsewhere it rises from the bottom edge, clear of
      // Android's navigation bar there.
      right: isCar ? keptClear.right : 0,
      bottom: isCar ? 0 : keptClear.bottom,
      child: ValueListenableBuilder<
        ({double rotation, double offsetX, double offsetY})
      >(
        valueListenable: _motion,
        child: RepaintBoundary(child: diskChild),
        builder: (context, motion, child) {
          return Transform(
            transform: Matrix4.identity()
              ..translateByDouble(-motion.offsetX, -motion.offsetY, 0.0, 1.0)
              ..scaleByDouble(0.9, 0.9, 0.9, 1.0),
            alignment: Alignment.center,
            child: Stack(
              alignment: Alignment.center,
              children: [
                shadowLayer,
                Transform.rotate(
                  angle: motion.rotation,
                  alignment: Alignment.center,
                  child: child,
                ),
              ],
            ),
          );
        },
      ),
    );
  }
}
