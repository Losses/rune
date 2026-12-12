import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:local_notifier/local_notifier.dart';
import 'package:bitsdojo_window/bitsdojo_window.dart';
import 'package:flutter_window_close/flutter_window_close.dart';
import 'package:window_manager/window_manager.dart';

import '../bindings/bindings.dart';
import '../constants/configurations.dart';
import '../widgets/assistant/assistant_window.dart';
import '../widgets/visualizer/engine/windows_shader_warmup_process.dart';
import 'platform.dart';
import 'settings_manager.dart';

final settingsManager = SettingsManager();

class CloseManager {
  bool forceClose = false;

  String? notificationTitle;
  String? notificationSubtitle;

  /// Installs the desktop close handler before showing the window.
  Future<void> initialize() async {
    if (kIsWeb) return;
    if (Platform.isLinux) {
      if (isHeadlessLinux) return;
      // flutter_window_close destroys the GTK window from a worker thread.
      WindowManager.instance.getCurrent()?.addListener(_onWindowEvent);
    } else if (Platform.isWindows || Platform.isMacOS) {
      FlutterWindowClose.setWindowShouldCloseHandler(_shouldExit);
    }
  }

  Future<void> _onWindowEvent(WindowEvent event) async {
    if (event is! WindowCloseRequestedEvent) return;
    if (!await _shouldExit()) {
      event.request.cancel();
    }
  }

  Future<bool> _shouldExit() async {
    if (forceClose) {
      if (Platform.isWindows) {
        WindowsShaderWarmupProcess.instance.cancel();
      }
      await settingsManager.flush();
      return true;
    }

    final behavior = await settingsManager.getValue<String>(
      kClosingWindowBehaviorKey,
    );
    if (behavior == 'exit') {
      if (Platform.isWindows) {
        WindowsShaderWarmupProcess.instance.cancel();
      }
      await settingsManager.flush();
      return true;
    }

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

  Future<void> close() async {
    if (!kIsWeb &&
        (Platform.isWindows || Platform.isMacOS || Platform.isLinux)) {
      forceClose = true;
      PauseRequest().sendSignalToRust();
      await settingsManager.flush();
      if (Platform.isWindows) {
        WindowsShaderWarmupProcess.instance.cancel();
      }
      unawaited($assistantWindow?.dispose());
      appWindow.close();
    }
  }
}

final $closeManager = CloseManager();
