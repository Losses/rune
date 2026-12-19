import '../../providers/responsive_providers.dart';

/// Band and dock use a back button, Zune omits trailing controls and a phone's
/// navigation links need the full row. Share this rule with the header so
/// exactly one period button is reachable, including in forced layouts.
bool historyPeriodInPage(ResponsiveProvider responsive) {
  if (responsive.smallerOrEqualTo(DeviceType.phone)) return true;
  return switch (responsive.getActiveDeviceType(DeviceType.values)) {
    DeviceType.band ||
    DeviceType.dock ||
    DeviceType.zune ||
    DeviceType.phone => true,
    _ => false,
  };
}

/// Shared by the standard stage and Timeline's lazy month list. Both use the
/// space left by navigation, playback controls and the user's text scaling.
bool historyUsesPanorama(
  DeviceType breakpoint,
  double usable,
  double height,
  double scale,
) => switch (breakpoint) {
  DeviceType.desktop ||
  DeviceType.tv ||
  DeviceType.tablet ||
  DeviceType.station ||
  DeviceType.car ||
  DeviceType.fish ||
  DeviceType.belt => usable >= 650 && height >= 180,
  DeviceType.zune ||
  DeviceType.phone ||
  DeviceType.mobile ||
  DeviceType.band ||
  DeviceType.dock => false,
};
