import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../providers/app_scale.dart';

/// A single coordinate space for the Navigator, its overlays and all app UI.
class AppViewport extends StatelessWidget {
  const AppViewport({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final (factor, base, automatic) = context
        .select<AppScaleProvider, (double, double, bool)>(
          (scale) =>
              (scale.scaleFactor, scale.automaticBase, scale.isAutomatic),
        );
    final media = MediaQuery.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final size = constraints.biggest / factor;
        final scaledMedia = media
            .copyWith(
              size: size,
              // Automatic sets the size of the text itself, and the text gets
              // what the zoom leaves.
              textScaler: automatic
                  ? AutomaticTextScaler(
                      system: media.textScaler,
                      base: base,
                      zoom: factor,
                    )
                  : media.textScaler,
              devicePixelRatio: media.devicePixelRatio * factor,
              padding: media.padding / factor,
              viewPadding: media.viewPadding / factor,
              viewInsets: media.viewInsets / factor,
              systemGestureInsets: media.systemGestureInsets / factor,
              displayFeatures: media.displayFeatures
                  .map(
                    (feature) => ui.DisplayFeature(
                      bounds: Rect.fromLTRB(
                        feature.bounds.left / factor,
                        feature.bounds.top / factor,
                        feature.bounds.right / factor,
                        feature.bounds.bottom / factor,
                      ),
                      type: feature.type,
                      state: feature.state,
                    ),
                  )
                  .toList(),
            )
            .applyDisplayCornerRadii(
              media.displayCornerRadii == null
                  ? null
                  : media.displayCornerRadii! / factor,
            );
        return FittedBox(
          alignment: Alignment.topLeft,
          child: SizedBox.fromSize(
            size: size,
            child: MediaQuery(data: scaledMedia, child: child),
          ),
        );
      },
    );
  }
}

/// What is left of the text size Automatic gives once the interface is zoomed
/// by [zoom]. Text ends up `max(base * min(f, s(f)), s(f))` for a font size
/// `f` and the [system] text size `s`: at or below the default size it is
/// [base] times the system's, so a smaller system size still makes it
/// smaller, and above that it is the system's. A zoom held at the layout
/// floor leaves the rest to this scaler, so that the text still reaches its
/// size.
@immutable
class AutomaticTextScaler extends TextScaler {
  const AutomaticTextScaler({
    required this.system,
    required this.base,
    required this.zoom,
  });

  /// The text scaler of the system, which gives `s(f)` in the formula above.
  final TextScaler system;

  /// The base scale of Automatic ([AppScaleProvider.automaticBase]): the
  /// factor text at or below the default size is scaled by.
  final double base;

  /// The zoom the interface is scaled by ([AppScaleProvider.scaleFactor]).
  /// This scaler divides the text size by it, as the zoom scales the text
  /// again.
  final double zoom;

  double _target(double fontSize) {
    final scaled = system.scale(fontSize);
    return math.max(base * math.min(fontSize, scaled), scaled);
  }

  @override
  double scale(double fontSize) => _target(fontSize) / zoom;

  @override
  // Required by TextScaler, which deprecates it.
  // ignore: deprecated_member_use
  double get textScaleFactor => _target(1.0) / zoom;

  @override
  bool operator ==(Object other) =>
      other is AutomaticTextScaler &&
      other.system == system &&
      other.base == base &&
      other.zoom == zoom;

  @override
  int get hashCode => Object.hash(system, base, zoom);

  @override
  String toString() => 'automatic text, base ${base}x, zoom ${zoom}x: $system';
}
