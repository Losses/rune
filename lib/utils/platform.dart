import 'dart:io';

import 'package:device_info_plus/device_info_plus.dart';
import 'package:flutter/foundation.dart';

import 'rune_log.dart';

/// Checks if the current environment is a desktop environment.
bool get isDesktop {
  if (kIsWeb) return false;
  return [
    TargetPlatform.windows,
    TargetPlatform.linux,
    TargetPlatform.macOS,
  ].contains(defaultTargetPlatform);
}

bool? _isTvOSOverride;

/// Whether this build runs on an Apple TV.
///
/// The flutter-tvos engine keeps `Platform.isIOS` true and
/// `defaultTargetPlatform` at [TargetPlatform.iOS] on tvOS, so a check for iOS
/// alone also holds there. Only the operating system's name tells them apart.
bool get isTvOS =>
    _isTvOSOverride ?? (!kIsWeb && Platform.operatingSystem == 'tvos');

/// Stands in for [isTvOS] in a test, which sets it back to null when it is
/// done.
@visibleForTesting
set debugIsTvOS(bool? value) => _isTvOSOverride = value;

/// Whether the device is driven by a remote or D-pad: there is no pointer and
/// no touch. Focus is then the only way to reach a control, so one control is
/// focused at all times and a text field is edited only after it is selected.
bool get usesDirectionalInput => isTvOS;

/// The kind of device an iOS build runs on.
enum IosDevice { iPhone, iPad, mac }

IosDevice? _iosDevice;

/// The device kind of this iOS build, or null off iOS and before
/// [detectIosDevice] has run.
IosDevice? get iosDevice => _iosDevice;

/// Stands in for [detectIosDevice] in a test, which sets it back to null when
/// it is done.
@visibleForTesting
set debugIosDevice(IosDevice? device) => _iosDevice = device;

/// Whether the interface scale can be Automatic on [device]: on an iPhone and
/// an iPad, not on an iOS app running on a Mac or off iOS.
bool supportsAutomaticScale(IosDevice? device) =>
    device == IosDevice.iPhone || device == IosDevice.iPad;

/// Reads the device kind once at startup. Does nothing off iOS.
Future<void> detectIosDevice() async {
  if (!Platform.isIOS) return;
  try {
    final info = await DeviceInfoPlugin().iosInfo;
    _iosDevice = iosDeviceOf(model: info.model, onMac: info.isiOSAppOnMac);
  } catch (error) {
    warn$('Could not detect the device model: $error');
  }
}

/// Maps the iOS device [model] (UIDevice.model) and whether the app runs as an
/// iOS app on a Mac to a device kind.
IosDevice iosDeviceOf({required String model, required bool onMac}) {
  if (onMac) return IosDevice.mac;
  if (model.startsWith('iPad')) return IosDevice.iPad;
  return IosDevice.iPhone;
}

/// Checks if the current environment is a phone or tablet OS with an on-screen
/// keyboard.
bool get isMobile {
  if (kIsWeb) return false;
  return [
    TargetPlatform.iOS,
    TargetPlatform.android,
  ].contains(defaultTargetPlatform);
}

/// The kiosk's flutter-pi runs on DRM without a display server and has no
/// window; a second assistant window needs a desktop display server.
bool get isHeadlessLinux {
  if (kIsWeb || !Platform.isLinux) return false;
  final env = Platform.environment;
  return env['DISPLAY'] == null && env['WAYLAND_DISPLAY'] == null;
}

/// Checks whether the process is running inside a Linux Flatpak sandbox.
///
/// Inspects the `FLATPAK_ID` environment variable first, then falls back to
/// checking whether `/.flatpak-info` exists.
bool detectFlatpak({
  required bool isLinux,
  required Map<String, String> environment,
  required bool Function() flatpakInfoExists,
}) {
  if (!isLinux) return false;
  final flatpakId = environment['FLATPAK_ID'];
  if (flatpakId != null && flatpakId.isNotEmpty) return true;
  return flatpakInfoExists();
}

/// Whether this process is running inside a Linux Flatpak sandbox.
bool get isFlatpak => detectFlatpak(
  isLinux: !kIsWeb && Platform.isLinux,
  environment: kIsWeb ? const {} : Platform.environment,
  flatpakInfoExists: () => File('/.flatpak-info').existsSync(),
);
