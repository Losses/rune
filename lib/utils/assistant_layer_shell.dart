import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../widgets/playback_controller/fft_visualize.dart';
import '../widgets/visualizer/visualizer_surface.dart';

/// Lets the Linux runner give the assistant window a compositor overlay role
/// (zwlr_layer_shell_v1) instead of a regular toplevel, so wlroots compositors
/// keep it above other windows, undecorated and placeable by the client.
///
/// The runner owns the Wayland calls because GTK must be touched on the main
/// thread. [attach] has to run before the window is shown; it reports false on
/// X11 and on compositors without layer-shell, where the caller falls back to
/// ordinary window positioning.
class AssistantLayerShell {
  AssistantLayerShell._();

  static const MethodChannel _channel = MethodChannel(
    'ci.not.rune/assistant_layer_shell',
  );

  /// Whether the Linux Wayland compositor is currently presenting frames for
  /// the main window. Turns false while the main window is scrolled completely
  /// off-screen or occluded, and returns to true the instant a frame callback
  /// fires again. Always true off Linux.
  static final ValueNotifier<bool> mainWindowVisible = ValueNotifier<bool>(true);

  static bool _listening = false;

  /// Starts listening for platform-to-Dart notifications on the layer-shell
  /// channel (currently main-window Wayland occlusion changes). Safe to call
  /// more than once.
  static void ensureListening() {
    if (!Platform.isLinux || _listening) return;
    _listening = true;
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'main_window_visibility') {
        final args = call.arguments;
        if (args is Map && args['visible'] is bool) {
          final visible = args['visible'] as bool;
          if (mainWindowVisible.value != visible) {
            mainWindowVisible.value = visible;
            VisualizerVisibilityCoordinator().setMainWindowVisibility(visible);
            FFTVisualizerRegistry().setWindowVisibility(visible);
          }
        }
      }
    });
  }

  /// Read every monitor's geometry, work area and scale on the GTK main thread,
  /// returned as ten doubles per monitor (see [rune_display_info]). The UI
  /// isolate caches this instead of calling GDK itself, which would race the
  /// platform thread. Empty off Linux, where the caller reads displays another
  /// way.
  static Future<List<double>> displayInfo() async {
    if (!Platform.isLinux) return const [];
    try {
      final list = await _channel.invokeMethod<List<dynamic>>(
        'display_info',
        const <String, Object?>{},
      );
      return list == null ? const [] : list.cast<double>();
    } on Object {
      return const [];
    }
  }

  /// Map [handle] without taking focus, above other windows and out of the
  /// taskbar, on the GTK main thread. Replaces nativeapi's window setters and
  /// show, which would touch GDK from the UI isolate and deadlock the platform
  /// thread.
  static Future<void> showWindow(int handle) async {
    if (!Platform.isLinux) return;
    try {
      await _channel.invokeMethod<void>('window_show', {'handle': handle});
    } on Object {
      // A lost window only costs the assistant; the app keeps running.
    }
  }

  /// Move a plain (non layer-shell) [handle] to a logical-pixel point on the GTK
  /// main thread, for the same reason as [showWindow].
  static Future<void> moveWindow(int handle, Offset point) async {
    if (!Platform.isLinux) return;
    try {
      await _channel.invokeMethod<void>('window_move', {
        'handle': handle,
        'x': point.dx,
        'y': point.dy,
      });
    } on Object {
      // A lost window only costs the assistant; the app keeps running.
    }
  }

  /// Prepare [handle] (a GtkWindow pointer) for the overlay role. Returns
  /// whether the session can show layer surfaces.
  static Future<bool> attach(int handle) async {
    if (!Platform.isLinux) return false;
    try {
      return await _channel.invokeMethod<bool>('attach', {'handle': handle}) ??
          false;
    } on Object {
      return false;
    }
  }

  /// Place the attached window at [rect], in logical pixels of its output.
  static Future<void> setRect(int handle, Rect rect) async {
    if (!Platform.isLinux) return;
    try {
      await _channel.invokeMethod<void>('set_rect', {
        'handle': handle,
        'x': rect.left,
        'y': rect.top,
        'width': rect.width,
        'height': rect.height,
      });
    } on Object {
      // A lost surface only costs the overlay; the window keeps rendering.
    }
  }

  /// Restrict pointer input to [rects], in surface-local logical pixels. The
  /// transparent remainder of the overlay clicks through to the windows below.
  static Future<void> setInput(int handle, List<Rect> rects) async {
    if (!Platform.isLinux) return;
    try {
      await _channel.invokeMethod<void>('set_input', {
        'handle': handle,
        'rects': [
          for (final rect in rects) ...[
            rect.left,
            rect.top,
            rect.width,
            rect.height,
          ],
        ],
      });
    } on Object {
      // A lost surface only costs the overlay; the window keeps rendering.
    }
  }

  /// Destroy the overlay role while the window's surface is still alive. Await
  /// this before destroying a mapped window: GDK destroys the surface without an
  /// unmap first, and a surface destroyed before its role object kills the
  /// Wayland connection.
  static Future<void> detach(int handle) async {
    if (!Platform.isLinux) return;
    try {
      await _channel.invokeMethod<void>('detach', {'handle': handle});
    } on Object {
      // A lost surface only costs the overlay; the window keeps rendering.
    }
  }
}