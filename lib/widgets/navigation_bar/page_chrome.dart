import 'dart:io';
import 'dart:math' as math;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../../providers/responsive_providers.dart';
import '../playback_controller/constants/playback_controller_height.dart';

import 'constants/navigation_bar_height.dart';

/// The 5× title uses a single em of line height, plus clearance for the links.
/// Keep the standard 92px slot when the user reduces the text size.
double navigationTitleHeight(TextScaler textScaler) =>
    math.max(92.0, textScaler.scale(17) * 5 + 7);

/// Top clearance needed for the full navigation bar so neither the 5x
/// [ParentLink] nor the sibling link row is clipped behind page content.
double effectiveFullNavigationBarHeight({
  TextScaler textScaler = TextScaler.noScaling,
  bool isAndroid = false,
}) => _navigationHeight(
  textScaler: textScaler,
  isAndroid: isAndroid,
  minimum: fullNavigationBarHeight,
  backButton: false,
);

double _navigationHeight({
  required TextScaler textScaler,
  required bool isAndroid,
  required double minimum,
  required bool backButton,
}) {
  final double topOffset = isAndroid ? 0.0 : -44.0;
  final double scaledFontSize = textScaler.scale(17.0);
  // ParentLink scales 17px text by 5x; CJK line height reaches ~1.4x.
  final double parentVisualBottom =
      topOffset +
      (backButton ? navigationBackParentHeight : scaledFontSize * 1.4 * 5.0);
  final double siblingVisualBottom =
      topOffset +
      (backButton
          ? navigationBackParentHeight
          : navigationTitleHeight(textScaler)) +
      math.max(48, scaledFontSize * 1.4 + (backButton ? 12 : 24));

  return math.max(
    minimum,
    math.max(parentVisualBottom, siblingVisualBottom).ceilToDouble(),
  );
}

/// What the app's own chrome takes from the edges of a page in a layout.
@immutable
class PageChrome {
  const PageChrome({
    required this.header,
    required this.controller,
    required this.disk,
  });

  /// The navigation bar at the top, or the room the back button takes there.
  final double header;

  /// The playback controller at the bottom.
  final double controller;

  /// The cover art disk, which stands in for the controller in the smallest
  /// layouts: at the bottom in the zune and dock layouts, at the right in the
  /// car layouts and those shorter.
  final EdgeInsets disk;

  @override
  bool operator ==(Object other) =>
      other is PageChrome &&
      other.header == header &&
      other.controller == controller &&
      other.disk == disk;

  @override
  int get hashCode => Object.hash(header, controller, disk);
}

/// The chrome of a page in the layout [responsive] has, in a [screen] of the
/// window's size at the interface scale.
PageChrome pageChromeFor(
  ResponsiveProvider responsive,
  Size screen, {
  TextScaler textScaler = TextScaler.noScaling,
  bool isAndroid = false,
}) {
  final double header;
  if (responsive.smallerOrEqualTo(DeviceType.dock, false)) {
    header = bandNavigationBarHeight;
  } else if (responsive.smallerOrEqualTo(DeviceType.band, false)) {
    header = 0;
  } else if (responsive.smallerOrEqualTo(DeviceType.car, false)) {
    header = _navigationHeight(
      textScaler: textScaler,
      isAndroid: isAndroid,
      minimum: carNavigationBarHeight,
      backButton: responsive.smallerOrEqualTo(DeviceType.fish),
    );
  } else {
    header = effectiveFullNavigationBarHeight(
      textScaler: textScaler,
      isAndroid: isAndroid,
    );
  }

  final diskAtBottom = responsive.smallerOrEqualTo(DeviceType.zune, false);
  final diskAtRight = responsive.smallerOrEqualTo(DeviceType.car, false);

  return PageChrome(
    header: header,
    controller: diskAtBottom || diskAtRight ? 0 : playbackControllerHeight,
    disk: EdgeInsets.only(
      right: diskAtRight ? screen.height / 3 : 0,
      bottom: diskAtBottom ? screen.width / 3 : 0,
    ),
  );
}

/// The chrome of a page in the layout and the window [context] is in.
///
/// It rebuilds [context] when the layout changes, and on a resize only when
/// the chrome changes with it: the disk follows the window, the rest does not.
PageChrome pageChromeOf(BuildContext context) {
  final responsive = Provider.of<ResponsiveProvider>(context);
  final textScaler = MediaQuery.textScalerOf(context);
  return context.select<ScreenSizeProvider, PageChrome>(
    (sizes) => pageChromeFor(
      responsive,
      sizes.screenSize,
      textScaler: textScaler,
      isAndroid: Platform.isAndroid,
    ),
  );
}
