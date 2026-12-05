// ignore_for_file: implementation_imports, invalid_use_of_internal_member

import 'dart:async';

import 'package:flutter/src/widgets/_window.dart';
import 'package:flutter/widgets.dart' hide Characters;
import 'package:nativeapi/nativeapi.dart' as native;
import 'package:window_manager/windowing.dart';

import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import 'pet_app.dart';

/// The desktop agent window the app opened, if any. The app keeps it here so a
/// later package can dismiss it or attach its pointer and focus listeners.
PetWindow? $petWindow;

/// Open the desktop agent window on a desktop that can show a second window.
/// Does nothing on the kiosk's headless Linux or off desktop.
Future<void> openPetWindow() async {
  if ($petWindow != null) return;
  $petWindow = await PetWindow.open();
}

/// The content size of the agent window, in logical pixels. The sheep's canvas
/// (see kBellamyCanvasWidth) is drawn into this box; the window itself is transparent
/// around it.
const Size kPetWindowSize = Size(240, 220);

/// The transparent, frameless, always-on-top window the desktop agent lives in.
///
/// It is a second Flutter window beside the main Rune window, created through
/// Flutter's experimental multi-window API and configured through nativeapi
/// (window_manager 0.7.2). The native window is frameless, kept above other
/// windows, left out of the taskbar, and given a fully transparent background so
/// only the sheep shows. It does not activate on show, so it never steals focus
/// from the main window.
///
/// The pointer events (click, double click, drag) and the focus-loss dismissal
/// come in a later package; [nativeWindow] and [controller] are exposed so that
/// package can attach its listeners.
class PetWindow {
  WindowController? _controller;
  native.Window? _nativeWindow;
  Character? _character;
  bool _disposed = false;

  /// The Flutter window controller backing the agent window, once opened.
  WindowController? get controller => _controller;

  /// The native window backing the agent window, once opened. A later package
  /// attaches its pointer and focus listeners here.
  native.Window? get nativeWindow => _nativeWindow;

  /// The character the window draws, once loaded.
  Character? get character => _character;

  /// Whether the window is open.
  bool get isOpen => _controller != null && !_disposed;

  /// Bring up the agent window and load Bellamy into it.
  ///
  /// Returns the opened window, or null when the platform cannot create a
  /// second window (the kiosk's headless Linux, or a platform without the
  /// windowing API). A failure here is logged and leaves the app running.
  static Future<PetWindow?> open() async {
    final window = PetWindow._();
    try {
      await window._open();
      return window;
    } on Object catch (error) {
      warn$('Could not open the desktop agent window: $error');
      await window.dispose();
      return null;
    }
  }

  PetWindow._();

  Future<void> _open() async {
    final character = await Characters().load('Bellamy');
    _character = character;

    final controller = WindowController(
      size: kPetWindowSize,
      title: 'Bellamy',
      delegate: _PetWindowDelegate(),
    );
    _controller = controller;

    final nativeWindow = nativeWindowOf(controller);
    _nativeWindow = nativeWindow;
    if (nativeWindow != null) {
      _configure(nativeWindow);
    }

    runWidget(
      Window(controller: controller, child: PetApp(character: character)),
    );

    nativeWindow?.showInactive();
    await character.show();
  }

  /// Make the window transparent, frameless, always-on-top and skip-taskbar,
  /// and rest it at the bottom right of the primary display's work area.
  void _configure(native.Window window) {
    window.backgroundColor = const native.Color(r: 0, g: 0, b: 0, a: 0);
    window.setFrameless(true);
    window.isAlwaysOnTop = true;
    window.isVisibleInTaskbar = false;
    // The agent watches the music; it must not take focus from the main window.
    window.isNonActivating = true;
    _restAtBottomRight(window);
  }

  void _restAtBottomRight(native.Window window) {
    final display = native.DisplayManager.instance.getPrimary();
    if (display == null) return;
    final area = display.workArea;
    const margin = 24.0;
    final x = area.x + area.width - kPetWindowSize.width - margin;
    final y = area.y + area.height - kPetWindowSize.height - margin;
    window.position = native.Point(x: x, y: y);
  }

  /// Close the window and unload the character. Safe to call more than once.
  Future<void> dispose() async {
    if (_disposed) return;
    _disposed = true;
    final character = _character;
    _character = null;
    final controller = _controller;
    _controller = null;
    _nativeWindow = null;
    try {
      await character?.hide();
      await Characters().unload('Bellamy');
    } on Object catch (error) {
      warn$('Could not unload the desktop agent: $error');
    }
    controller?.destroy();
  }
}

/// The agent window's lifecycle delegate. Closing the agent window dismisses the
/// agent; the focus-loss dismissal comes in a later package.
class _PetWindowDelegate extends WindowControllerDelegate {
  @override
  void onWindowCloseRequested(WindowController controller) {
    controller.destroy();
  }
}