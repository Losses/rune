import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'package:provider/provider.dart';

import '../start_screen/providers/start_screen_layout_manager.dart';
import '../tile/utils/tile_reveal_scope.dart';

class ManagedTurntileScreenItem extends StatefulWidget {
  final int groupId;
  final int row;
  final int column;
  final Widget child;
  final String? prefix;
  final int columns;
  final int rows;

  const ManagedTurntileScreenItem({
    super.key,
    required this.groupId,
    required this.row,
    required this.column,
    required this.child,
    this.prefix,
    this.columns = 1,
    this.rows = 1,
  });

  @override
  ManagedTurntileScreenItemState createState() =>
      ManagedTurntileScreenItemState();
}

class ManagedTurntileScreenItemState extends State<ManagedTurntileScreenItem>
    with SingleTickerProviderStateMixin {
  StartScreenLayoutManager? provider;

  late final AnimationController _controller;
  late final CurvedAnimation _curvedAnimation;
  final TileRevealController _revealController = TileRevealController();
  final GlobalKey _contentKey = GlobalKey();

  bool _entranceTriggered = false;
  bool _skipEntranceAnimation = false;
  bool _animationFinished = false;
  bool _waitedForContent = false;
  bool _useTurnAnimation = true;
  StartGroupItemData? _data;

  @override
  void initState() {
    super.initState();
    _controller = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 800),
    )..addStatusListener(_handleAnimationStatus);
    _curvedAnimation = CurvedAnimation(
      parent: _controller,
      curve: Curves.easeOutQuint,
    );
    _revealController.attachListener(_handleContentReadyChanged);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();

    final newProvider = Provider.of<StartScreenLayoutManager>(
      context,
      listen: false,
    );
    if (!identical(provider, newProvider)) {
      provider = newProvider;
      final newShow = _register();
      _applyRegistrationState(newShow);
    }
  }

  @override
  void didUpdateWidget(ManagedTurntileScreenItem oldWidget) {
    super.didUpdateWidget(oldWidget);

    // A retained tile can move or change its span when its group lays out
    // again, and the manager must not keep the old place and size.
    if (oldWidget.groupId != widget.groupId ||
        oldWidget.row != widget.row ||
        oldWidget.column != widget.column ||
        oldWidget.prefix != widget.prefix ||
        oldWidget.columns != widget.columns ||
        oldWidget.rows != widget.rows) {
      // A tile that is already visible does not hide again for its new place.
      final newShow = _register() || _entranceTriggered;
      if (newShow != _entranceTriggered) {
        _applyRegistrationState(newShow);
      }
    }
  }

  /// Registers the tile and returns whether it is to be shown at once.
  bool _register() {
    if (_data != null) {
      provider?.unregisterItem(_data!);
    }

    final registerResult = provider?.registerItem(
      widget.groupId,
      widget.row,
      widget.column,
      startAnimation,
      widget.prefix,
      widget.columns,
      widget.rows,
      resetAnimation,
    );
    _data = registerResult?.data;
    return registerResult?.skipAnimation ?? true;
  }

  void _applyRegistrationState(bool showNow) {
    if (showNow) {
      _entranceTriggered = true;
      _skipEntranceAnimation = true;
      _useTurnAnimation = false;
      if (_revealController.isReady) {
        _controller.value = 1.0;
        if (!_animationFinished) {
          _scheduleSettledUnwrap();
        }
      } else {
        _waitedForContent = true;
        _controller.value = 0.0;
      }
    } else {
      _entranceTriggered = false;
      _skipEntranceAnimation = false;
      _animationFinished = false;
      _waitedForContent = false;
      _useTurnAnimation = true;
      _controller.value = 0.0;
    }
  }

  void _scheduleSettledUnwrap() {
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (_entranceTriggered &&
          _revealController.isReady &&
          !_waitedForContent &&
          !_animationFinished) {
        setState(() {
          _animationFinished = true;
        });
      }
    });
  }

  void _handleContentReadyChanged() {
    if (!mounted || _animationFinished) return;

    if (!_revealController.isReady) {
      // Keep the tile transparent and hold off any 3D flip-in until front-face
      // cover images finish decoding.
      _waitedForContent = true;
      if (_controller.isAnimating) {
        _controller.stop();
      }
      if (_controller.value != 0.0) {
        if (_useTurnAnimation &&
            SchedulerBinding.instance.schedulerPhase ==
                SchedulerPhase.persistentCallbacks) {
          SchedulerBinding.instance.addPostFrameCallback((_) {
            if (mounted && !_revealController.isReady) {
              _controller.value = 0.0;
            }
          });
        } else {
          _controller.value = 0.0;
        }
      }
      return;
    }

    if (_entranceTriggered) {
      _startRevealAnimation();
    }
  }

  void _startRevealAnimation() {
    if (_skipEntranceAnimation) {
      _useTurnAnimation = false;
      _controller.duration = const Duration(milliseconds: 200);
    } else {
      _useTurnAnimation = true;
      _controller.duration = const Duration(milliseconds: 800);
    }
    _controller.forward(from: 0.0);
  }

  void _handleAnimationStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed &&
        _entranceTriggered &&
        _revealController.isReady &&
        !_animationFinished &&
        mounted) {
      setState(() {
        _animationFinished = true;
      });
    }
  }

  void resetAnimation() {
    if (!mounted) return;
    if (_controller.isAnimating) {
      _controller.stop();
    }
    if (_controller.value != 0.0) {
      if (_useTurnAnimation &&
          SchedulerBinding.instance.schedulerPhase ==
              SchedulerPhase.persistentCallbacks) {
        SchedulerBinding.instance.addPostFrameCallback((_) {
          if (mounted && !_entranceTriggered) {
            _controller.value = 0.0;
          }
        });
      } else {
        _controller.value = 0.0;
      }
    }
    if (!_entranceTriggered &&
        !_skipEntranceAnimation &&
        !_animationFinished &&
        !_waitedForContent &&
        _useTurnAnimation) {
      return;
    }
    _entranceTriggered = false;
    _skipEntranceAnimation = false;
    _animationFinished = false;
    _waitedForContent = false;
    _useTurnAnimation = true;
    _safeSetState();
  }

  void _safeSetState() {
    if (!mounted) return;
    if (SchedulerBinding.instance.schedulerPhase ==
        SchedulerPhase.persistentCallbacks) {
      SchedulerBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          setState(() {});
        }
      });
    } else {
      setState(() {});
    }
  }

  void startAnimation() {
    if (!mounted) return;

    final alreadyVisibleAndReady =
        _entranceTriggered &&
        _revealController.isReady &&
        (_animationFinished || _controller.isAnimating);
    if (alreadyVisibleAndReady) return;

    setState(() {
      _entranceTriggered = true;
      _skipEntranceAnimation = false;
      _animationFinished = false;
      _useTurnAnimation = true;
    });

    if (_revealController.isReady) {
      _startRevealAnimation();
    }
  }

  @override
  void dispose() {
    _revealController.attachListener(null);
    _controller.removeStatusListener(_handleAnimationStatus);
    _curvedAnimation.dispose();
    _controller.dispose();
    if (_data != null) {
      provider?.unregisterItem(_data!);
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final scopedChild = TileRevealScope(
      key: _contentKey,
      controller: _revealController,
      child: widget.child,
    );

    if (_animationFinished && _revealController.isReady) {
      return scopedChild;
    }

    if (!_useTurnAnimation) {
      return FadeTransition(opacity: _curvedAnimation, child: scopedChild);
    }

    return FadeTransition(
      opacity: _curvedAnimation,
      child: AnimatedBuilder(
        animation: _curvedAnimation,
        builder: (context, child) {
          final value = (1.0 - _curvedAnimation.value) * 90.0;
          return Transform(
            alignment: Alignment((widget.column * -1.0) - 1.4, 0.0),
            transform: Matrix4.identity()
              ..setEntry(3, 2, 0.001)
              ..rotateY(value * math.pi / 180),
            child: child,
          );
        },
        child: scopedChild,
      ),
    );
  }
}
