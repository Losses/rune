import 'dart:io';

import 'package:device_info_plus/device_info_plus.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:permission_handler/permission_handler.dart';

import '../l10n/app_localizations.dart';
import 'dialogs/information/confirm.dart';
import 'l10n.dart';
import 'router/navigation.dart';
import 'rune_log.dart';

bool? _debugOnAndroid;
int? _debugAndroidSdkInt;

/// Stands in for the Android platform check in a test, which sets it back to
/// null when it is done.
@visibleForTesting
set debugOnAndroid(bool? value) => _debugOnAndroid = value;

/// Stands in for the device's Android SDK level in a test, which sets it back
/// to null when it is done.
@visibleForTesting
set debugAndroidSdkInt(int? value) => _debugAndroidSdkInt = value;

/// Whether Rune may read a local folder library on this device. On Android
/// this asks for the audio media read permission, the all-files access on
/// Android 11+, and the playback notification on Android 13+. A permission
/// the system will not prompt for leads to a dialog offering the app settings
/// instead of a silent pass.
Future<bool> requestAndroidLibraryPermissions() async {
  if (!(_debugOnAndroid ?? Platform.isAndroid)) return true;

  final sdkInt = await _androidSdkInt();

  // Permission.audio maps to READ_MEDIA_AUDIO, which only exists on Android
  // 13+; below it the plugin reports the group as denied, so ask for the
  // legacy READ_EXTERNAL_STORAGE through Permission.storage instead.
  final media = sdkInt >= 33 ? Permission.audio : Permission.storage;
  if (!await _grantOrResolve(media, (s) => s.storagePermissionMedia)) {
    return false;
  }

  // Below Android 11 the plugin reports this permission as restricted, since
  // the system has no all-files access there; the media read covers reads.
  if (sdkInt >= 30 &&
      !await _grantOrResolve(
        Permission.manageExternalStorage,
        (s) => s.storagePermissionAllFiles,
      )) {
    return false;
  }

  if (sdkInt >= 33) {
    // The playback foreground service shows a notification; without this the
    // notification stays hidden. Playback itself works either way, so a
    // denial here does not block the library.
    final status = await Permission.notification.status;
    if (status.isDenied) await Permission.notification.request();
  }
  return true;
}

Future<int> _androidSdkInt() async {
  final debug = _debugAndroidSdkInt;
  if (debug != null) return debug;
  try {
    final info = await DeviceInfoPlugin().androidInfo;
    return info.version.sdkInt;
  } catch (error) {
    warn$('Could not read the Android SDK level: $error');
    return 33;
  }
}

Future<bool> _grantOrResolve(
  Permission permission,
  String Function(AppLocalizations) explanation,
) async {
  var status = await permission.status;
  if (status.isGranted) return true;
  if (status.isDenied) {
    status = await permission.request();
    if (status.isGranted) return true;
  }
  return _resolveInSettings(permission, explanation);
}

Future<bool> _resolveInSettings(
  Permission permission,
  String Function(AppLocalizations) explanation,
) async {
  if (!$$hasRootNavigator) return false;
  final context = $$state().context;
  if (!context.mounted) return false;
  final s = S.of(context);
  final open = await showConfirmDialog(
    context: context,
    title: s.storagePermissionTitle,
    subtitle: explanation(s),
    yesLabel: s.settings,
    noLabel: s.cancel,
  );
  if (open != true) return false;
  await openAppSettings();
  return (await permission.status).isGranted;
}