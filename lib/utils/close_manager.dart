import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:local_notifier/local_notifier.dart';
import 'package:bitsdojo_window/bitsdojo_window.dart';
import 'package:flutter_window_close/flutter_window_close.dart';
import 'package:window_manager/window_manager.dart';

import '../constants/configurations.dart';
import 'settings_manager.dart';

final settingsManager = SettingsManager();

class CloseManager with WindowListener {
  bool forceClose = false;
  bool _handlingClose = false;

  String? notificationTitle;
  String? notificationSubtitle;

  /// Installs the desktop close handler before showing the window.
  Future<void> initialize() async {
    if (kIsWeb) return;
    if (Platform.isLinux) {
      // flutter_window_close destroys the GTK window from a worker thread.
      await windowManager.ensureInitialized();
      windowManager.addListener(this);
      await windowManager.setPreventClose(true);
    } else if (Platform.isWindows || Platform.isMacOS) {
      FlutterWindowClose.setWindowShouldCloseHandler(_shouldExit);
    }
  }

  @override
  Future<void> onWindowClose() async {
    if (_handlingClose) return;
    _handlingClose = true;
    try {
      if (await _shouldExit() || forceClose) {
        // This disables close interception and asks GTK to close on its main
        // thread. Ignore the close event it emits in response.
        windowManager.removeListener(this);
        await windowManager.destroy();
      }
    } finally {
      _handlingClose = false;
    }
  }

  Future<bool> _shouldExit() async {
    if (forceClose) return true;

    final behavior = await settingsManager.getValue<String>(
      kClosingWindowBehaviorKey,
    );
    if (behavior == 'exit') return true;

    appWindow.hide();

    final notificationShown = await settingsManager.getValue<bool>(
      kCloseNotificationShownKey,
    );
    if (notificationShown != true && (Platform.isWindows || Platform.isLinux)) {
      LocalNotification(
        title: notificationTitle ?? '',
        body: notificationSubtitle ?? '',
      ).show();
      settingsManager.setValue<bool>(kCloseNotificationShownKey, true);
    }
    return false;
  }

  close() {
    if (!kIsWeb &&
        (Platform.isWindows || Platform.isMacOS || Platform.isLinux)) {
      forceClose = true;
      appWindow.close();
    }
  }
}

final $closeManager = CloseManager();
