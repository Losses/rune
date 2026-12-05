import 'dart:io';

import 'package:flutter/services.dart';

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
}