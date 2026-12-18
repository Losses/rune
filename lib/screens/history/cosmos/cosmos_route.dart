import 'dart:math' as math;
import 'dart:typed_data';

import 'cosmos_camera.dart';
import 'cosmos_map.dart';

/// Motion in route index space. A new destination interrupts the previous
/// flight at the position it would have reached on this frame.
class CosmosRouteCursor {
  int _target = 0;
  double _from = 0, _time = 1, _position = 0;

  /// Fractional stop, used by both the beacon and the light segment ahead.
  double get position => _position;

  /// Restore the destination's crosshairs as the beacon comes to rest.
  bool get moving => (_position - _target).abs() > .002;

  /// Begin a different route, or honor a request for reduced motion.
  void reset(int stop) {
    _from = _position = stop.toDouble();
    _target = stop;
    _time = 1;
  }

  /// Advance in real time, independent of the camera's integration cap.
  bool advance(double seconds, int stop) {
    if (_time < 1) {
      _time = math.min(1.0, _time + seconds / .52);
      final t = _time, u = 1 - t;
      final eased = t < .5 ? 4 * t * t * t : 1 - 4 * u * u * u;
      _position = _from + (_target - _from) * eased;
    }
    if (stop != _target) {
      _from = _position;
      _target = stop;
      _time = 0;
    }
    return _time < 1;
  }
}

/// A bounded window of a journey, preserving both endpoints for each leg.
/// The base stroke and moving highlight share one natural cubic in world space.
class CosmosRoute {
  CosmosRoute(this.start, this.stops, {List<int>? indices})
    : assert(indices == null || indices.length == stops.length),
      indices =
          indices ??
          List.generate(stops.length, (i) => start + i, growable: false);

  static const subdivisions = 32;
  static const highlightSteps = 48;
  static const radius = 128;
  final int start;
  final List<CosmosPosition> stops;
  final List<int> indices;
  int get end => indices.isEmpty ? start - 1 : indices.last;
  late final _spline = _solve(stops);

  /// Length of the one-leg highlight in stop units, shortened on arrival.
  double highlightLength(double from) => math.min(1.0, end - from);

  /// A sample of the sliding segment. Samples on opposite sides of a stop
  /// share the same tangent as the base spline.
  CosmosPosition highlightAt(double from, int step) =>
      at(from + highlightLength(from) * step / highlightSteps);

  /// Lazily cache the base path. A camera fit needs only the actual stops.
  late final List<CosmosPosition> samples = stops.length < 2
      ? stops
      : List.generate(
          (stops.length - 1) * subdivisions + 1,
          (i) => _atLocal(i / subdivisions),
          growable: false,
        );

  /// Evaluate the exact cubic at any fractional, absolute route position.
  /// The 48-step highlight can cross a knot between consecutive frames.
  CosmosPosition at(double position) {
    if (position <= indices.first) return stops.first;
    if (position >= indices.last) return stops.last;
    if (indices.last - indices.first == stops.length - 1) {
      return _atLocal(position - indices.first);
    }
    var low = 0;
    var high = indices.length - 1;
    while (low + 1 < high) {
      final mid = (low + high) >> 1;
      if (indices[mid] <= position) {
        low = mid;
      } else {
        high = mid;
      }
    }
    final span = indices[high] - indices[low];
    final local = span <= 0
        ? low.toDouble()
        : low + (position - indices[low]) / span;
    return _atLocal(local);
  }

  CosmosPosition _atLocal(double local) {
    if (local <= 0) return stops.first;
    if (local >= stops.length - 1) return stops.last;
    final i = local.floor();
    final t = local - i, u = 1 - t;
    if (t == 0) return stops[i];
    final (factors, second) = _spline;
    return stops[i].toward(stops[i + 1], t) +
        second[i] * ((u * u * u - u) * factors[i]) +
        second[i + 1] * ((t * t * t - t) * factors[i]);
  }

  /// Exaggerate the small differences between monthly centroids while
  /// retaining their original center and relative spacing.
  static List<CosmosPosition> monthly(List<CosmosPosition> stops) {
    if (stops.length <= 1) return stops;
    final center = stops.reduce((a, b) => a + b) * (1 / stops.length);
    var extent = .05;
    for (final p in stops) {
      extent = math.max(extent, (p - center).length);
    }
    final gain = math.min(5.2, .96 / extent);
    return [for (final p in stops) center + (p - center) * gain];
  }

  static (Float64List, List<CosmosPosition>) _solve(List<CosmosPosition> p) {
    final n = p.length - 1;
    // Centripetal knots give short and long legs comparable curvature.
    // The small offset keeps consecutive visits to one song well-defined.
    final h = Float64List(n);
    for (var i = 0; i < n; i++) {
      h[i] = math.sqrt((p[i + 1] - p[i]).length + .02);
    }
    // Thomas elimination with all three coordinates as a single vector.
    final diagonal = Float64List(n);
    final second = List<CosmosPosition>.filled(n + 1, (x: 0, y: 0, z: 0));
    for (var i = 1; i < n; i++) {
      final factor = i == 1 ? 0.0 : h[i - 1] / diagonal[i - 1];
      diagonal[i] = 2 * (h[i - 1] + h[i]) - factor * h[i - 1];
      final slope =
          (p[i + 1] - p[i]) * (1 / h[i]) - (p[i] - p[i - 1]) * (1 / h[i - 1]);
      second[i] = slope * 6 - second[i - 1] * factor;
    }
    for (var i = n - 1; i > 0; i--) {
      second[i] = (second[i] - second[i + 1] * h[i]) * (1 / diagonal[i]);
    }
    for (var i = 0; i < n; i++) {
      h[i] = h[i] * h[i] / 6;
    }
    return (h, second);
  }
}
