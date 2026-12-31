import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';

import '../collection_item.dart';
import 'utils/reveal_config.dart';
import 'utils/reveal_effect_painter.dart';
import 'utils/reveal_effect_controller.dart';
import 'widgets/reveal_effect_context.dart';

class AxReveal extends StatefulWidget {
  final Widget child;
  final RevealConfig config;

  const AxReveal({
    super.key,
    required this.child,
    this.config = const RevealConfig(),
  });

  @override
  State<AxReveal> createState() => _AxRevealState();
}

class _AxRevealState extends State<AxReveal> {
  RevealEffectController? _controller;
  Offset? _mouseDownPosition;
  int? _activeTouchPointer;
  bool _touchCancelled = false;

  @override
  didChangeDependencies() {
    super.didChangeDependencies();
    if (_controller == null) {
      _controller = RevealEffectController(context, widget.config);
    } else {
      _controller!.updateContext(RevealEffectContext.of(context));
    }
    _controller!.updateScrollable(Scrollable.maybeOf(context));
  }

  @override
  void didUpdateWidget(covariant AxReveal oldWidget) {
    super.didUpdateWidget(oldWidget);
    _controller!.config = widget.config;
  }

  @override
  void dispose() {
    _controller?.dispose();
    super.dispose();
  }

  void _handleMouseDown(PointerDownEvent event) {
    _mouseDownPosition = event.position;
    if (event.kind == PointerDeviceKind.touch) {
      _activeTouchPointer = event.pointer;
      _touchCancelled = false;
    } else {
      _activeTouchPointer = null;
      _touchCancelled = false;
    }
    _controller!.mouseDown();
  }

  void _handlePointerMove(PointerMoveEvent event) {
    if (event.pointer == _activeTouchPointer &&
        !_touchCancelled &&
        _mouseDownPosition != null &&
        (event.position - _mouseDownPosition!).distance > kTouchSlop) {
      _touchCancelled = true;
      _mouseDownPosition = null;
      _controller!.cancelPress();
    }
  }

  void _handleMouseUp(PointerUpEvent event) {
    if (event.pointer == _activeTouchPointer) {
      final wasCancelled = _touchCancelled;
      _activeTouchPointer = null;
      _touchCancelled = false;
      if (wasCancelled) return;
    }
    _controller!.mouseUp();
  }

  void _handlePointerCancel(PointerCancelEvent event) {
    if (event.pointer == _activeTouchPointer) {
      _activeTouchPointer = null;
      _touchCancelled = false;
      _mouseDownPosition = null;
    }
    _controller!.cancelPress();
  }

  @override
  Widget build(BuildContext context) {
    return Listener(
      key: _controller!.widgetKey,
      onPointerDown: _handleMouseDown,
      onPointerMove: _handlePointerMove,
      onPointerUp: _handleMouseUp,
      onPointerCancel: _handlePointerCancel,
      child: ListenableBuilder(
        listenable: _controller!,
        builder: (context, child) {
          final localPosition = _controller!.localPosition;
          if (localPosition == null) {
            return CustomPaint(child: child);
          }
          final logicFrame = _controller!.mouseDownAnimateLogicFrame;
          final renderBox =
              _controller!.widgetKey.currentContext?.findRenderObject()
                  as RenderBox?;
          final mouseDownPosition =
              _mouseDownPosition != null && renderBox != null
              ? renderBox.globalToLocal(_mouseDownPosition!)
              : null;
          return CustomPaint(
            foregroundPainter: RevealEffectPainter(
              mousePosition: localPosition,
              mouseReleased: _controller!.mouseReleased,
              mouseDownPosition: mouseDownPosition,
              logicFrame: logicFrame,
              config: widget.config,
            ),
            child: child,
          );
        },
        child: RepaintBoundary(child: widget.child),
      ),
    );
  }
}

class AxReveal0 extends StatelessWidget {
  final Widget child;
  const AxReveal0({super.key, required this.child});

  @override
  Widget build(BuildContext context) {
    final brightness = FluentTheme.of(context).brightness;

    return AxReveal(
      config: brightness == Brightness.dark
          ? defaultLightRevealConfig
          : defaultDarkRevealConfig,
      child: child,
    );
  }
}
