import 'dart:math';

import 'package:flutter/gestures.dart'
    show PointerPanZoomUpdateEvent, computeHitSlop;
import 'package:flutter/widgets.dart';
import 'package:vector_math/vector_math_64.dart';

enum TiltMode { absolute, relateive }

class AxPressure extends StatefulWidget {
  final Widget child;
  final bool invert;
  final double tiltFactor;
  final double tiltDepth;
  final double perspective;
  final double zoomFactor;
  final TiltMode tiltMode;

  const AxPressure({
    super.key,
    required this.child,
    this.invert = false,
    this.tiltFactor = 10,
    this.tiltDepth = 50,
    this.perspective = 800,
    this.zoomFactor = 16,
    this.tiltMode = TiltMode.relateive,
  });

  @override
  AxPressureState createState() => AxPressureState();
}

class AxPressureState extends State<AxPressure> {
  final GlobalKey _childKey = GlobalKey();
  Matrix4? _transform;
  Size? _viewportSize;
  double? _pixelRatio;
  Offset? _pressOrigin;
  bool _ignorePointer = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final size = MediaQuery.sizeOf(context);
    final ratio = MediaQuery.devicePixelRatioOf(context);
    if (_viewportSize != null &&
        (size != _viewportSize || ratio != _pixelRatio)) {
      _ignorePointer = _pressOrigin != null;
      _resetTransform();
    }
    _viewportSize = size;
    _pixelRatio = ratio;
  }

  @override
  void initState() {
    super.initState();
    _resetTransform();
  }

  void _resetTransform() {
    // At rest (no rotation or Z translation), every 2D vertex has z == 0 so
    // the perspective entry (3, 2) has zero effect. Leave transform null so
    // Container omits the TransformLayer entirely when idle.
    _transform = null;
  }

  void _updateTransform(Offset localPosition, Size size) {
    final halfW = size.width / 2;
    final halfH = size.height / 2;

    final centerX = (localPosition.dx - halfW).clamp(-halfW, halfW);
    final centerY = (localPosition.dy - halfH).clamp(-halfH, halfH);

    List<double> degFactors;
    if (widget.tiltMode == TiltMode.absolute) {
      final sinX = widget.tiltDepth / halfW;
      final sinY = widget.tiltDepth / halfH;
      final degX = asin(sinX.clamp(-0.99, 0.99)) * 180 / pi;
      final degY = asin(sinY.clamp(-0.99, 0.99)) * 180 / pi;
      degFactors = [degX, degY];
    } else if (widget.tiltMode == TiltMode.relateive) {
      degFactors = [widget.tiltFactor, widget.tiltFactor];
    } else {
      throw ArgumentError('tiltMode should be "absolute" or "relative"');
    }

    final ax =
        (centerX / size.width) * degFactors[0] * (widget.invert ? -1 : 1);
    final ay =
        (centerY / size.height) * degFactors[1] * (widget.invert ? 1 : -1);

    final z =
        (pow(centerX.abs(), 2) + pow(centerY.abs(), 2)) /
            (pow(size.width / 2, 2) + pow(size.height / 2, 2)) -
        1;

    setState(() {
      _transform = Matrix4.identity()
        ..setEntry(3, 2, 1 / widget.perspective)
        ..rotateX(-ay * pi / 180)
        ..rotateY(-ax * pi / 180)
        ..translateByVector3(Vector3(0.0, 0.0, -z * widget.zoomFactor));
    });
  }

  void _press(PointerEvent event) {
    _pressOrigin = event.position;
    _ignorePointer = false;
    _updateTransform(event.localPosition, context.size!);
  }

  void _release(PointerEvent event) {
    _pressOrigin = null;
    if (_ignorePointer) {
      _ignorePointer = false;
      return;
    }
    setState(_resetTransform);
  }

  void _pan(PointerPanZoomUpdateEvent event) {
    if (_ignorePointer) return;
    _updateTransform(event.localPosition + event.localPan, context.size!);
  }

  @override
  Widget build(BuildContext context) {
    // A two-finger scroll should move the row as a unit. Tilting the tile
    // under the cursor as well makes it snap back when the fingers lift.
    final inScrollView = Scrollable.maybeOf(context) != null;
    return Listener(
      onPointerDown: _press,
      onPointerMove: (event) {
        final origin = _pressOrigin;
        if (_ignorePointer || origin == null) return;
        // End the press as soon as a touch can become a scroll, including
        // horizontal drags starting inside a vertically scrollable pane.
        if (inScrollView &&
            ScrollConfiguration.of(context).dragDevices.contains(event.kind)) {
          final slop = computeHitSlop(
            event.kind,
            MediaQuery.maybeGestureSettingsOf(context),
          );
          if ((event.position - origin).distanceSquared > slop * slop) {
            _ignorePointer = true;
            setState(_resetTransform);
            return;
          }
        }
        _updateTransform(event.localPosition, context.size!);
      },
      onPointerUp: _release,
      onPointerCancel: _release,
      onPointerPanZoomStart: inScrollView ? null : _press,
      onPointerPanZoomUpdate: inScrollView ? null : _pan,
      onPointerPanZoomEnd: inScrollView ? null : _release,
      child: Transform(
        transform: _transform ?? Matrix4.identity(),
        alignment: Alignment.center,
        child: KeyedSubtree(key: _childKey, child: widget.child),
      ),
    );
  }
}
