import 'dart:io';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/services.dart';

import '../l10n/app_localizations.dart';
import 'dialogs/information/confirm.dart';
import 'l10n.dart';
import 'router/navigation.dart';
import 'rune_log.dart';

const _channel = MethodChannel('ci.not.rune/media_permissions');

enum _Permission { audio, allFiles, notification }

bool? _debugOnAndroid;
bool _requestInProgress = false;
Future<bool>? _notificationRequest;

/// Stands in for the Android platform check in a test, which sets it back to
/// null when it is done.
@visibleForTesting
set debugOnAndroid(bool? value) => _debugOnAndroid = value;

/// Whether Rune may read a local folder library on this device. On Android
/// this asks for the audio media read permission, the all-files access on
/// Android 11+, and the playback notification on Android 13+. A permission
/// the system will not prompt for leads to a dialog offering the app settings
/// instead of a silent pass.
Future<bool> requestAndroidLibraryPermissions() async {
  if (!(_debugOnAndroid ?? Platform.isAndroid)) return true;

  // Only the caller that starts the permission flow may continue to the picker.
  if (_requestInProgress) return false;
  _requestInProgress = true;
  try {
    return await _requestPermissions();
  } finally {
    _requestInProgress = false;
  }
}

Future<bool> _requestPermissions() async {
  // Ask for media read access before opening any other permission prompts.
  final sdkInt = (await _channel.invokeMethod<int>('sdkInt'))!;
  if (!await _grantOrResolve(
    _Permission.audio,
    (s) => s.storagePermissionMedia,
  )) {
    return false;
  }

  // All-files access exists from Android 11.
  if (sdkInt >= 30 &&
      !await _grantOrResolve(
        _Permission.allFiles,
        (s) => s.storagePermissionAllFiles,
      )) {
    return false;
  }

  if (sdkInt >= 33) {
    // The playback foreground service shows a notification; without this the
    // notification stays hidden. Playback itself works either way, so a
    // denial here does not block the library.
    try {
      await _requestNotification();
    } on PlatformException catch (error) {
      warn$('Could not request playback notification permission: $error');
    }
  }
  return true;
}

/// Checks whether Android has granted Rune all-files access.
Future<bool> hasAndroidAllFilesAccess() async =>
    Platform.isAndroid &&
    await _invokePermission('isGranted', _Permission.allFiles);

/// Runs the optional notification permission request and returns whether the OS
/// has a runtime permission to request.
Future<bool> requestAndroidNotificationPermission() async {
  if (!Platform.isAndroid) return false;
  final sdkInt = (await _channel.invokeMethod<int>('sdkInt'))!;
  if (sdkInt < 33) return false;
  await _requestNotification();
  return true;
}

// Playback and sync share the same system permission prompt.
Future<bool> _requestNotification() => _notificationRequest ??=
    _invokePermission('request', _Permission.notification).whenComplete(() {
      _notificationRequest = null;
    });

Future<bool> _invokePermission(String method, _Permission permission) async =>
    await _channel.invokeMethod<bool>(method, permission.name) ?? false;

Future<bool> _grantOrResolve(
  _Permission permission,
  String Function(AppLocalizations) explanation,
) async {
  if (await _invokePermission('request', permission)) return true;
  return _resolveInSettings(permission, explanation);
}

Future<bool> _resolveInSettings(
  _Permission permission,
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
  return _invokePermission('openSettings', permission);
}
