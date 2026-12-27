import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/scheduler.dart';
import 'package:provider/provider.dart';

import '../tile/utils/tile_reveal_scope.dart';
import 'providers/start_screen_layout_manager.dart';

class ManagedStartScreenItem extends StatefulWidget {
  final int groupId;
  final int row;
  final int column;
  final double width;
  final double height;
  final Widget child;
  final String? prefix;
  final int columns;
  final int rows;

  const ManagedStartScreenItem({
    super.key,
    required this.groupId,
    required this.row,
    required this.column,
    required this.width,
    required this.height,
    required this.child,
    this.prefix,
    this.columns = 1,
    this.rows = 1,
  });

  @override
  ManagedStartScreenItemState createState() => ManagedStartScreenItemState();
}

class ManagedStartScreenItemState extends State<ManagedStartScreenItem>
    with SingleTickerProviderStateMixin {
  StartScreenLayoutManager? provider;

  AnimationController? _controller;
  final TileRevealController _revealController = TileRevealController();
  final GlobalKey _contentKey = GlobalKey();

  bool _entranceTriggered = false;
  bool _skipEntranceAnimation = false;
  bool _animationFinished = false;
  bool _waitedForContent = false;
  bool _pendingStart = false;
  int _startGeneration = 0;
  StartGroupItemData? _data;

  AnimationController _ensureController() {
    return _controller ??= AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 300),
    )..addStatusListener(_handleAnimationStatus);
  }

  @override
  void initState() {
    super.initState();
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
      _register();
    }
  }

  @override
  void didUpdateWidget(ManagedStartScreenItem oldWidget) {
    super.didUpdateWidget(oldWidget);

    // A retained tile can move or change its span when its group lays out
    // again, and the manager must not keep the old place and size.
    if (oldWidget.groupId != widget.groupId ||
        oldWidget.row != widget.row ||
        oldWidget.column != widget.column ||
        oldWidget.prefix != widget.prefix ||
        oldWidget.columns != widget.columns ||
        oldWidget.rows != widget.rows) {
      _register(keepShown: true);
    }
  }

  void _register({bool keepShown = false}) {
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
    // A tile that is already visible does not hide again for its new place.
    final shouldShow =
        (keepShown && _entranceTriggered) ||
        (registerResult?.skipAnimation ?? true);
    _data = registerResult?.data;

    if (shouldShow) {
      _pendingStart = false;
      _startGeneration++;
      _entranceTriggered = true;
      _skipEntranceAnimation = true;
      if (_revealController.isReady) {
        _controller?.value = 1.0;
        if (!_animationFinished) {
          _scheduleSettledUnwrap();
        }
      } else {
        _waitedForContent = true;
        _controller?.value = 0.0;
      }
    } else {
      _pendingStart = false;
      _startGeneration++;
      _entranceTriggered = false;
      _skipEntranceAnimation = false;
      _animationFinished = false;
      _waitedForContent = false;
      _controller?.value = 0.0;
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

  void _beginForwardAnimation({required Duration duration}) {
    final createdController = _controller == null;
    final controller = _ensureController();
    controller.duration = duration;
    controller.forward(from: 0.0);
    if (createdController) {
      _safeSetState();
    }
  }

  void _handleContentReadyChanged() {
    if (!mounted || _animationFinished) return;

    if (!_revealController.isReady) {
      // Synchronously clamp opacity to 0 before the first frame paints so
      // partially decoded covers never flash.
      _waitedForContent = true;
      _pendingStart = false;
      final controller = _controller;
      if (controller != null) {
        if (controller.isAnimating) {
          controller.stop();
        }
        if (controller.value != 0.0) {
          controller.value = 0.0;
        }
      }
      return;
    }

    if (_entranceTriggered) {
      _pendingStart = false;
      _beginForwardAnimation(
        duration: Duration(milliseconds: _skipEntranceAnimation ? 200 : 300),
      );
    }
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
    _pendingStart = false;
    _startGeneration++;
    final controller = _controller;
    if (controller != null) {
      if (controller.isAnimating) {
        controller.stop();
      }
      if (controller.value != 0.0) {
        controller.value = 0.0;
      }
    }
    if (!_entranceTriggered &&
        !_skipEntranceAnimation &&
        !_animationFinished &&
        !_waitedForContent) {
      return;
    }
    _entranceTriggered = false;
    _skipEntranceAnimation = false;
    _animationFinished = false;
    _waitedForContent = false;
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
        (_animationFinished ||
            _pendingStart ||
            (_controller?.isAnimating ?? false));
    if (alreadyVisibleAndReady) return;

    final generation = ++_startGeneration;
    setState(() {
      _entranceTriggered = true;
      _skipEntranceAnimation = false;
      _animationFinished = false;
      _waitedForContent = false;
      final controller = _ensureController();
      if (controller.isAnimating) {
        controller.stop();
      }
      controller.value = 0.0;
    });

    if (_revealController.hasRegisteredContent) {
      _pendingStart = false;
      if (_revealController.isReady) {
        _beginForwardAnimation(duration: const Duration(milliseconds: 300));
      }
      return;
    }

    // While !_entranceTriggered the child subtree is not mounted, so wait one
    // frame for a descendant cover grid to register its readiness gate in
    // didChangeDependencies before starting the fade-in.
    _pendingStart = true;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted || generation != _startGeneration || !_pendingStart) return;
      _pendingStart = false;
      if (_entranceTriggered &&
          !_animationFinished &&
          _revealController.isReady) {
        _beginForwardAnimation(duration: const Duration(milliseconds: 300));
      }
    });
  }

  @override
  void dispose() {
    _revealController.attachListener(null);
    _controller?.removeStatusListener(_handleAnimationStatus);
    _controller?.dispose();
    if (_data != null) {
      provider?.unregisterItem(_data!);
    }
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!_entranceTriggered) {
      return SizedBox(width: widget.width, height: widget.height);
    }

    final scopedChild = TileRevealScope(
      key: _contentKey,
      controller: _revealController,
      child: widget.child,
    );

    if (_animationFinished) {
      return SizedBox(
        width: widget.width,
        height: widget.height,
        child: scopedChild,
      );
    }

    final controller = _controller;
    if (controller == null) {
      if (_skipEntranceAnimation && _revealController.isReady) {
        return SizedBox(
          width: widget.width,
          height: widget.height,
          child: scopedChild,
        );
      }
      return SizedBox(
        width: widget.width,
        height: widget.height,
        child: Opacity(opacity: 0.0, child: scopedChild),
      );
    }

    return SizedBox(
      width: widget.width,
      height: widget.height,
      child: FadeTransition(opacity: controller, child: scopedChild),
    );
  }
}
