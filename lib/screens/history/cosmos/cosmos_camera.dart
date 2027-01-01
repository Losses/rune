import 'dart:math' as math;
import 'dart:ui';

import 'cosmos_map.dart';

const _origin = (x: 0.0, y: 0.0, z: 0.0);

/// Shared world-space origin for default [CosmosCameraPose] values.
const CosmosPosition kCosmosOrigin = _origin;

/// Immutable snapshot of a Cosmos camera's orbital orientation, focus target,
/// distance, and horizontal optical-center shift.
class CosmosCameraPose {
  const CosmosCameraPose({
    this.yaw = .48,
    this.pitch = .54,
    this.distance = 2.35,
    this.focus = kCosmosOrigin,
    this.shift = 0.0,
  });

  final double yaw;
  final double pitch;
  final double distance;
  final CosmosPosition focus;
  final double shift;

  /// Wraps an angular delta into the shortest signed range `[-pi, pi]`.
  static double shortestAngleDelta(double from, double to) {
    if (!from.isFinite || !to.isFinite) return 0.0;
    final rawDiff = to - from;
    if (!rawDiff.isFinite) return 0.0;
    var delta = rawDiff % (2 * math.pi);
    if (delta > math.pi) delta -= 2 * math.pi;
    return delta;
  }

  /// Linearly interpolates between poses [a] and [b] at fraction [t], taking
  /// the shortest angular path for [yaw].
  static CosmosCameraPose lerp(
    CosmosCameraPose a,
    CosmosCameraPose b,
    double t,
  ) => CosmosCameraPose(
    yaw: a.yaw + shortestAngleDelta(a.yaw, b.yaw) * t,
    pitch: a.pitch + (b.pitch - a.pitch) * t,
    distance: a.distance + (b.distance - a.distance) * t,
    focus: a.focus.toward(b.focus, t),
    shift: a.shift + (b.shift - a.shift) * t,
  );

  @override
  bool operator ==(Object other) =>
      other is CosmosCameraPose &&
      other.yaw == yaw &&
      other.pitch == pitch &&
      other.distance == distance &&
      other.focus == focus &&
      other.shift == shift;

  @override
  int get hashCode => Object.hash(yaw, pitch, distance, focus, shift);

  @override
  String toString() =>
      'CosmosCameraPose(yaw: $yaw, pitch: $pitch, distance: $distance, '
      'focus: $focus, shift: $shift)';
}

/// Operations in the common coordinate system of stars, guides and paths.
extension CosmosVector on CosmosPosition {
  CosmosPosition operator +(CosmosPosition b) =>
      (x: x + b.x, y: y + b.y, z: z + b.z);
  CosmosPosition operator -(CosmosPosition b) =>
      (x: x - b.x, y: y - b.y, z: z - b.z);
  CosmosPosition operator *(double scale) =>
      (x: x * scale, y: y * scale, z: z * scale);
  double get length => math.sqrt(x * x + y * y + z * z);

  /// Interpolates between projections in world space, before perspective.
  CosmosPosition toward(CosmosPosition b, double t) =>
      (x: x + (b.x - x) * t, y: y + (b.y - y) * t, z: z + (b.z - z) * t);
}

/// The drawer is always on the physical right. Only the optical center and
/// available framing area move, so opening it never stretches the star field.
class CosmosViewport {
  factory CosmosViewport(
    Size size, {
    double shift = 0,
    double topInset = 0,
    double bottomInset = 0,
  }) {
    final usableHeight = math.max(0.0, size.height - topInset - bottomInset);
    final topBand = math.min(240.0, usableHeight * .24);
    final bottomBand = math.min(58.0, usableHeight * .08);
    final safeHeight = math.max(
      math.min(180.0, usableHeight),
      usableHeight - topBand - bottomBand,
    );
    final top = usableHeight < 220
        ? topInset + (usableHeight - math.min(usableHeight, 180.0)) * .5
        : topInset +
              math.min(
                topBand,
                math.max(0.0, usableHeight - safeHeight - bottomBand),
              );
    return CosmosViewport._(
      focal: size.shortestSide * .88,
      safeWidth: math.max(
        math.min(220.0, math.max(0.0, size.width - shift)),
        size.width - 40 - shift,
      ),
      safeHeight: safeHeight,
      centerX: math.max(0.0, size.width - shift) * .5,
      top: top,
    );
  }

  const CosmosViewport._({
    required this.focal,
    required this.safeWidth,
    required this.safeHeight,
    required this.centerX,
    required double top,
  }) : _top = top;

  final double focal, safeWidth, safeHeight, centerX, _top;
  double get centerY => _top + safeHeight * .5;
}

class _Basis {
  _Basis(double yaw, double pitch)
    : cy = math.cos(yaw),
      sy = math.sin(yaw),
      cp = math.cos(pitch),
      sp = math.sin(pitch);
  final double cy, sy, cp, sp;

  CosmosPosition rotate(CosmosPosition p) {
    final z = p.z * cy - p.x * sy;
    return (x: p.x * cy + p.z * sy, y: p.y * cp - z * sp, z: p.y * sp + z * cp);
  }

  CosmosPosition inverse(CosmosPosition p) {
    final z = -p.y * sp + p.z * cp;
    return (x: p.x * cy - z * sy, y: p.y * cp + p.z * sp, z: p.x * sy + z * cy);
  }
}

/// Screen position and camera-space depth used for fog, size and hit testing.
typedef CosmosProjected = ({Offset point, double depth});

/// Immutable frame snapshot. Compute trigonometry only once per frame.
class CosmosProjection {
  CosmosProjection._(this._view, CosmosCamera camera)
    : _basis = _Basis(camera.yaw, camera.pitch),
      _focus = camera.focus,
      _distance = camera.distance;

  final _Basis _basis;
  final CosmosViewport _view;
  final CosmosPosition _focus;
  final double _distance;

  /// Discard anything behind the near plane, including hidden hit targets.
  CosmosProjected? call(CosmosPosition point) {
    final rotated = _basis.rotate(point - _focus);
    final depth = _distance - rotated.z;
    if (depth <= .18) return null;
    final factor = _view.focal / depth;
    return (
      point: Offset(
        _view.centerX + rotated.x * factor,
        _view.centerY - rotated.y * factor,
      ),
      depth: depth,
    );
  }
}

/// Complete persisted camera snapshot including manual orbit, pan, and zoom
/// offsets so returning to Cosmos restores the exact interactive view.
class CosmosSavedCameraState {
  const CosmosSavedCameraState({
    required this.pose,
    this.pan = kCosmosOrigin,
    this.zoomRatio = 1.0,
    this.userAdjusted = false,
  });

  final CosmosCameraPose pose;
  final CosmosPosition pan;
  final double zoomRatio;
  final bool userAdjusted;

  @override
  bool operator ==(Object other) =>
      other is CosmosSavedCameraState &&
      other.pose == pose &&
      other.pan == pan &&
      other.zoomRatio == zoomRatio &&
      other.userAdjusted == userAdjusted;

  @override
  int get hashCode => Object.hash(pose, pan, zoomRatio, userAdjusted);
}

/// Target-following orbital camera. Pan and zoom are offsets from the framing
/// of the current highlights, so they survive a new lens or viewport size.
class CosmosCamera {
  double yaw = .48, pitch = .54, distance = 2.35;
  CosmosPosition focus = _origin;
  double _targetYaw = .48, _targetPitch = .54, _baseDistance = 2.35;
  CosmosPosition _baseFocus = _origin, _pan = _origin;
  double _zoomRatio = 1;
  bool userAdjusted = false;

  double get _targetDistance => (_baseDistance * _zoomRatio).clamp(.3, 4.8);

  /// Returns an immutable snapshot of the camera's current pose.
  CosmosCameraPose pose({double shift = 0}) => CosmosCameraPose(
    yaw: yaw,
    pitch: pitch,
    distance: distance,
    focus: focus,
    shift: shift,
  );

  /// Returns a complete persisted snapshot including manual offsets.
  CosmosSavedCameraState saveState({double shift = 0}) =>
      CosmosSavedCameraState(
        pose: pose(shift: shift),
        pan: _pan,
        zoomRatio: _zoomRatio,
        userAdjusted: userAdjusted,
      );

  /// Restores a previously saved camera state including manual offsets.
  void restoreState(CosmosSavedCameraState saved) {
    final p = saved.pose;
    final pan = saved.pan;
    if (!p.yaw.isFinite ||
        !p.pitch.isFinite ||
        !p.distance.isFinite ||
        !p.focus.x.isFinite ||
        !p.focus.y.isFinite ||
        !p.focus.z.isFinite ||
        !pan.x.isFinite ||
        !pan.y.isFinite ||
        !pan.z.isFinite ||
        !saved.zoomRatio.isFinite ||
        saved.zoomRatio <= 0) {
      return;
    }
    yaw = _targetYaw = p.yaw;
    pitch = _targetPitch = p.pitch.clamp(-1.22, 1.22);
    _zoomRatio = saved.zoomRatio.clamp(.45, 2.8);
    distance = p.distance.clamp(.3, 4.8);
    focus = p.focus;
    _pan = pan;
    _baseDistance = distance / _zoomRatio;
    _baseFocus = focus - _pan;
    userAdjusted = saved.userAdjusted;
  }

  /// Snaps both current and target camera state directly to [pose].
  void applyPose(CosmosCameraPose pose) {
    yaw = _targetYaw = pose.yaw;
    pitch = _targetPitch = pose.pitch;
    distance = _baseDistance = pose.distance;
    focus = _baseFocus = pose.focus;
    _pan = _origin;
    _zoomRatio = 1;
    userAdjusted = false;
  }

  /// Computes the exact initial fitted [CosmosCameraPose] that [CosmosSky]
  /// starts at for the given [highlights] and viewport geometry.
  static CosmosCameraPose computeInitialPose(
    List<CosmosPosition> highlights,
    Size size, {
    double hudInset = 0,
    double topInset = 0,
    double bottomInset = 0,
    bool route = false,
  }) {
    if (highlights.isEmpty || size.isEmpty) {
      return CosmosCameraPose(shift: hudInset);
    }
    final framingView = CosmosViewport(
      size,
      shift: hudInset,
      topInset: topInset,
      bottomInset: bottomInset,
    );
    final camera = CosmosCamera();
    camera.fit(
      framingView,
      highlights,
      route: route,
      preserveOffsets: false,
    );
    camera.advance(0, immediate: true);
    return camera.pose(shift: hudInset);
  }

  /// Freeze the current pose for all projection and hit tests in this frame.
  CosmosProjection project(CosmosViewport view) =>
      CosmosProjection._(view, this);

  /// Check the automatic framing at the final panel width. Deliberate pan
  /// and zoom are independent offsets and must not trigger a correction.
  bool clipsHorizontally(
    CosmosViewport view,
    List<CosmosPosition> points, {
    required bool route,
  }) {
    final basis = _Basis(_targetYaw, _targetPitch);
    final edge = math.max(0.0, view.centerX - _markerRadius(route));
    for (final point in points) {
      final p = basis.rotate(point - _baseFocus);
      if (p.x.abs() * view.focal > edge * (_baseDistance - p.z)) return true;
    }
    return false;
  }

  // The route crosshair ends 20 px from its center. An individual star's
  // longer crosshair needs 25 px plus its stroke.
  static double _markerRadius(bool route) => route ? 20 : 26;

  /// Orbit with the primary pointer or translate in the current yaw plane.
  void drag(Offset delta, {bool pan = false}) {
    userAdjusted = true;
    if (pan) {
      _pan += (
        x: -delta.dx * .003 * math.cos(yaw),
        y: delta.dy * .003,
        z: -delta.dx * .003 * math.sin(yaw),
      );
    } else {
      _targetYaw += delta.dx * .007;
      _targetPitch = (_targetPitch + delta.dy * .007).clamp(-1.22, 1.22);
    }
  }

  /// Apply an incremental magnification, with the selected group as pivot.
  void zoom(double factor) {
    if (factor > 0) {
      userAdjusted = true;
      _zoomRatio = (_zoomRatio / factor).clamp(.45, 2.8);
    }
  }

  /// Wheel motion is multiplicative and independent of event frequency.
  void wheel(double deltaY) {
    userAdjusted = true;
    _zoomRatio = (_zoomRatio * math.exp(deltaY * .0014)).clamp(.45, 2.8);
  }

  void _resetOffsets() {
    _pan = _origin;
    _zoomRatio = 1;
  }

  // Find the dominant span across a pair or multi-stop trajectory and apply the
  // smallest yaw correction showing at least 90% of the best projected length
  // within ±0.7 radians. The common world length cancels in the ratio.
  void _revealSpan(List<CosmosPosition> points) {
    if (points.length < 2) return;
    CosmosPosition a = points.first;
    CosmosPosition b = points.last;
    if (points.length == 2) {
      // Exact pair.
    } else if (points.length <= 64) {
      var maxDistSq = -1.0;
      for (var i = 0; i < points.length; i++) {
        for (var j = i + 1; j < points.length; j++) {
          final d = points[j] - points[i];
          final sq = d.x * d.x + d.y * d.y + d.z * d.z;
          if (sq > maxDistSq) {
            maxDistSq = sq;
            a = points[i];
            b = points[j];
          }
        }
      }
    } else {
      final center = points.reduce((p, q) => p + q) * (1 / points.length);
      var farSq = -1.0;
      for (final p in points) {
        final d = p - center;
        final sq = d.x * d.x + d.y * d.y + d.z * d.z;
        if (sq > farSq) {
          farSq = sq;
          a = p;
        }
      }
      farSq = -1.0;
      for (final p in points) {
        final d = p - a;
        final sq = d.x * d.x + d.y * d.y + d.z * d.z;
        if (sq > farSq) {
          farSq = sq;
          b = p;
        }
      }
    }
    final line = b - a;
    if (line.length < 1e-6) return;
    final lengths = List<double>.filled(29, 0);
    var best = 0.0;
    for (var i = -14; i <= 14; i++) {
      final p = _Basis(_targetYaw + i * .05, _targetPitch).rotate(line);
      final length = math.sqrt(p.x * p.x + p.y * p.y);
      lengths[i + 14] = length;
      best = math.max(best, length);
    }
    for (var i = 0; i <= 14; i++) {
      if (lengths[14 + i] >= best * .9) {
        _targetYaw += i * .05;
        return;
      }
      if (lengths[14 - i] >= best * .9) {
        _targetYaw -= i * .05;
        return;
      }
    }
  }

  /// Frame the selection and its nearest neighbor, or a whole route.
  /// Ten alternating passes center and size the projected bounds. Transform
  /// each point only once since every correction is in the camera plane.
  void fit(
    CosmosViewport view,
    List<CosmosPosition> points, {
    bool route = false,
    bool preserveOffsets = false,
    bool resetOrientation = false,
  }) {
    if (points.isEmpty) return;
    if (resetOrientation) {
      _targetYaw = .48;
      _targetPitch = .54;
      userAdjusted = false;
    }
    if (!preserveOffsets) {
      _resetOffsets();
      if (points.length >= 2) _revealSpan(points);
    }
    final basis = _Basis(_targetYaw, _targetPitch);
    final rotated = points.map(basis.rotate).toList(growable: false);
    var minX = double.infinity, minY = double.infinity, minZ = double.infinity;
    var maxX = -double.infinity,
        maxY = -double.infinity,
        maxZ = -double.infinity;
    for (final p in rotated) {
      minX = math.min(minX, p.x);
      maxX = math.max(maxX, p.x);
      minY = math.min(minY, p.y);
      maxY = math.max(maxY, p.y);
      minZ = math.min(minZ, p.z);
      maxZ = math.max(maxZ, p.z);
    }
    var x = (minX + maxX) * .5, y = (minY + maxY) * .5;
    final z = (minZ + maxZ) * .5;
    // Rune can allocate a slot smaller than the prototype's canvas minimum.
    // Leave enough room for the beacon instead of clipping its two edges.
    final radius = _markerRadius(route);
    final maxAvailableX = math.max(1.0, view.safeWidth * .5 - radius);
    final maxAvailableY = math.max(1.0, view.safeHeight * .5 - radius);
    final availableX = view.safeWidth < 220
        ? maxAvailableX
        : math.min(
            maxAvailableX,
            math.max(90.0, view.safeWidth * (route ? .64 : .4)),
          );
    final availableY = view.safeHeight < 180
        ? maxAvailableY
        : math.min(
            maxAvailableY,
            math.max(70.0, view.safeHeight * (route ? .64 : .4)),
          );
    final sx = view.focal / availableX;
    final sy = view.focal / availableY;
    final floor = math.max(route ? .35 : .3, maxZ - z + (route ? .34 : .24));

    double solveDistance() {
      var d = floor;
      for (final p in rotated) {
        final scale = math.max((p.x - x).abs() * sx, (p.y - y).abs() * sy);
        d = math.max(d, p.z - z + scale);
      }
      return math.min(3.4, d);
    }

    var d = solveDistance();
    for (var pass = 0; pass < 10; pass++) {
      minX = minY = double.infinity;
      maxX = maxY = -double.infinity;
      for (final p in rotated) {
        final depth = math.max(.2, d - p.z + z);
        final nx = (p.x - x) / depth, ny = (p.y - y) / depth;
        minX = math.min(minX, nx);
        maxX = math.max(maxX, nx);
        minY = math.min(minY, ny);
        maxY = math.max(maxY, ny);
      }
      x += (minX + maxX) * .5 * d;
      y += (minY + maxY) * .5 * d;
      final half = math.max((maxX - minX) * sx, (maxY - minY) * sy) * .5;
      final tight = d * (half > 0 ? math.max(.6, half) : 1);
      d = math.max(floor, math.min(solveDistance(), tight));
    }
    _baseFocus = basis.inverse((x: x, y: y, z: z));
    _baseDistance = d;
  }

  /// Advance by elapsed wall time, returning whether another frame is needed.
  /// Stop at subpixel precision to leave the UI thread idle at rest.
  bool advance(double seconds, {bool immediate = false}) {
    final rotating = advanceRotation(seconds, immediate: immediate);
    return advanceFocus(seconds, immediate: immediate) || rotating;
  }

  /// The compass follows pointer movement independently of library updates.
  bool advanceRotation(double seconds, {bool immediate = false}) {
    if (immediate ||
        ((_targetYaw - yaw).abs() < 1e-7 &&
            (_targetPitch - pitch).abs() < 1e-7)) {
      yaw = _targetYaw;
      pitch = _targetPitch;
      return false;
    }
    final alpha = 1 - math.exp(-9.5 * seconds.clamp(0.0, .05));
    yaw += (_targetYaw - yaw) * alpha;
    pitch += (_targetPitch - pitch) * alpha;
    return true;
  }

  /// Apply translation after the current frame has received any new
  /// selection, lens, route or viewport from the parent.
  bool advanceFocus(double seconds, {bool immediate = false}) {
    final target = _baseFocus + _pan;
    final dist = _targetDistance;
    if (immediate ||
        ((dist - distance).abs() < 1e-7 && (target - focus).length < 1e-7)) {
      distance = dist;
      focus = target;
      return false;
    }
    final alpha = 1 - math.exp(-9.5 * seconds.clamp(0.0, .05));
    distance += (dist - distance) * alpha;
    focus = focus.toward(target, alpha);
    return true;
  }
}
