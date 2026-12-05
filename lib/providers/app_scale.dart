import 'dart:math' as math;
import 'dart:ui' show FlutterView;

import 'package:flutter/widgets.dart';

import '../constants/configurations.dart';
import '../utils/kept_clear.dart';
import '../utils/settings_manager.dart';
import 'responsive_providers.dart';

/// The shortest side, in points, from which a screen counts as a tablet's.
const _tabletShortSide = 600.0;

/// The width, in points, an upright phone layout is zoomed to: just inside
/// zune, the last layout before the phone's own.
const _phoneLayoutWidth = 340.0;

/// The step the zoom is lowered by while looking for the layout floor.
const _floorStep = 0.01;

/// The narrowest width, in points, any layout a phone is made for has.
const _narrowestPhoneLayout = 121.0;

/// The zoom Automatic starts from, by the [screen] the app is on: what makes
/// the interface a readable size on it, apart from the system text size.
///
/// A phone's is the zoom at which its upright layout is 340 pt wide, just
/// inside zune, and at least 1. A tablet's ([isIPad], or a screen at least
/// 600 pt across its short side, such as an unfolded iPhone Duo) is
/// `shortSide / 680`, kept between 1.15 and 1.35. A [screen] that is not a
/// finite, positive size gives 1.
double automaticBaseScale(Size screen, {required bool isIPad}) {
  if (!screen.isFinite || screen.width <= 0 || screen.height <= 0) return 1.0;
  final shortSide = screen.shortestSide;
  if (isIPad || shortSide >= _tabletShortSide) {
    return (shortSide / 680).clamp(1.15, 1.35);
  }
  return math.max(1.0, shortSide / _phoneLayoutWidth);
}

/// The zoom of Automatic: the larger of [base] and the system [textScale],
/// held at the layout floor. Where that zoom would turn a phone's layout
/// ([isPhoneLayoutSize]) into a strip or the dock, it is the largest zoom
/// below it, in steps of 0.01, that keeps one, or 1 where none does. [area] is
/// the window less the insets kept clear of, before any zoom.
///
/// The text size has no cap: what the zoom leaves of it is scaled on the text
/// alone (see `AutomaticTextScaler`).
double automaticZoom({
  required double base,
  required double textScale,
  required Size area,
}) {
  var desired = math.max(base, textScale);
  if (!desired.isFinite || desired <= 1 || !area.isFinite) return 1.0;
  // A layout of a phone is at least 121 pt wide, so no zoom above this keeps
  // one; the search starts there and stays short whatever the text size is.
  desired = math.min(desired, area.width / _narrowestPhoneLayout);
  for (var step = 0; ; step++) {
    final zoom = desired - step * _floorStep;
    if (zoom <= 1) return 1.0;
    if (isPhoneLayoutSize(area / zoom)) return zoom;
  }
}

/// The interface scale: a percentage the user picks, or, where it is
/// supported, Automatic: a zoom made from the screen and the system text size.
class AppScaleProvider extends ChangeNotifier with WidgetsBindingObserver {
  AppScaleProvider({
    Future<Object?> Function()? read,
    Future<void> Function(int)? write,
    this.supportsAutomatic = false,
    this.isIPad = false,
  }) : _read =
           read ??
           (() => SettingsManager().getValue<Object>(kInterfaceScaleKey)),
       _write =
           write ??
           ((value) =>
               SettingsManager().setValue<int>(kInterfaceScaleKey, value)) {
    if (supportsAutomatic) {
      _percentage = automatic;
      _refreshAutomatic(notify: false);
      WidgetsBinding.instance.addObserver(this);
    }
  }

  /// The stored choice of Automatic ([automaticZoom] from the
  /// [automaticBase]) in place of a percentage.
  static const automatic = 0;

  static const supportedPercentages = <int>[75, 100, 125, 150, 175, 200];

  /// Whether [automatic] can be chosen, which then is the default.
  final bool supportsAutomatic;

  /// Whether this is an iPad, whose screen always counts as a tablet's.
  final bool isIPad;
  final Future<Object?> Function() _read;
  final Future<void> Function(int) _write;
  int _percentage = 100;
  double _automaticBase = 1.0;
  double _automaticZoom = 1.0;
  Future<void> _writes = Future.value();
  int _revision = 0;
  bool _disposed = false;

  /// The choice without a stored one: Automatic where that is supported, else
  /// 100%.
  int get defaultPercentage => supportsAutomatic ? automatic : 100;

  int get percentage => _percentage;

  /// Whether the scale is Automatic rather than a percentage.
  bool get isAutomatic => _percentage == automatic;

  double get scaleFactor => isAutomatic ? _automaticZoom : _percentage / 100;

  /// The zoom Automatic starts from on this screen: what text at the default
  /// size is scaled by. 1 when the scale is not Automatic.
  double get automaticBase => isAutomatic ? _automaticBase : 1.0;

  void _refreshAutomatic({bool notify = true}) {
    final dispatcher = WidgetsBinding.instance.platformDispatcher;
    var base = 1.0;
    var zoom = 1.0;
    final views = dispatcher.views;
    final ratio = views.isEmpty ? 0.0 : views.first.devicePixelRatio;
    if (ratio > 0) {
      final view = views.first;
      // The area the layout is chosen by, as ScreenSizeProvider has it.
      final window = view.physicalSize / ratio;
      final keptClear = keptClearOf(
        EdgeInsets.fromViewPadding(view.viewPadding, ratio),
      );
      base = automaticBaseScale(_baseSizeOf(view, window), isIPad: isIPad);
      zoom = automaticZoom(
        base: base,
        textScale: dispatcher.textScaleFactor,
        area: Size(
          math.max(0.0, window.width - keptClear.horizontal),
          math.max(0.0, window.height - keptClear.vertical),
        ),
      );
    }
    if (base == _automaticBase && zoom == _automaticZoom) return;
    _automaticBase = base;
    _automaticZoom = zoom;
    if (notify && isAutomatic) notifyListeners();
  }

  /// The size the base is made from, in points.
  ///
  /// On an iPad it is the display, which Split View, Slide Over and Stage
  /// Manager leave as it is; where the display tells nothing usable, or is not
  /// there, the [window]. The display is the one at its default size, so an
  /// iPad set to More Space gets the base of the default.
  ///
  /// Elsewhere it is the [window]: an iPhone's is the whole screen in the
  /// points the app has, as Display Zoom and the smaller iPhones have them (the
  /// display of Flutter is in native pixels there, and is not updated), and it
  /// follows an iPhone Duo as it is folded and unfolded. A pane of an iPhone
  /// Duo's Split View on its inner display is a window of about 330 pt, and
  /// gets the base of a phone, nearly 1.
  Size _baseSizeOf(FlutterView view, Size window) {
    if (!isIPad) return window;
    try {
      final display = view.display;
      final ratio = display.devicePixelRatio;
      final size = display.size / ratio;
      if (ratio > 0 && size.isFinite && size.width > 0 && size.height > 0) {
        return size;
      }
    } catch (_) {
      // A view without a display.
    }
    return window;
  }

  @override
  void didChangeTextScaleFactor() => _refreshAutomatic();

  @override
  void didChangeMetrics() => _refreshAutomatic();

  Future<void> initialize() async {
    final revision = _revision;
    final value = await _read();
    if (_disposed || revision != _revision) return;
    final validated = value is int && _isSupported(value)
        ? value
        : defaultPercentage;
    if (_percentage != validated) {
      _percentage = validated;
      notifyListeners();
    }
  }

  bool _isSupported(int value) =>
      supportedPercentages.contains(value) ||
      (supportsAutomatic && value == automatic);

  @override
  void dispose() {
    if (supportsAutomatic) WidgetsBinding.instance.removeObserver(this);
    _disposed = true;
    super.dispose();
  }

  Future<void> setPercentage(int value) {
    if (!_isSupported(value)) {
      throw ArgumentError.value(value, 'value', 'Unsupported interface scale');
    }
    _revision++;
    // A failed write must not prevent later choices from being saved.
    final operation = _writes.catchError((Object _) {}).then((_) async {
      if (_percentage == value) return;
      await _write(value);
      if (_disposed) return;
      _percentage = value;
      notifyListeners();
    });
    _writes = operation;
    return operation;
  }
}
