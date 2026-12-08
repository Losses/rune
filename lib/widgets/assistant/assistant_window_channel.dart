import 'dart:async';

import 'package:flutter/services.dart';

/// What the assistant child needs from its native runner: monitor geometry,
/// window placement, the click-through input region, show and detach.
///
/// All rects cross this boundary in logical pixels. [setRect] takes the
/// window's screen rect; [setInput] takes surface-local rects.
abstract class AssistantWindowPlatform {
  /// The monitors as a flat list: ten doubles per monitor — geometry x, y, w,
  /// h, work area x, y, w, h, scale, isPrimary — all in logical pixels except
  /// scale itself.
  Future<List<double>> displayInfo();

  /// Place the window at [rect], in logical screen pixels, without focusing it.
  Future<void> setRect(Rect rect);

  /// Restrict pointer input to [rects], in surface-local logical pixels. An
  /// empty list makes the whole window click-through.
  Future<void> setInput(List<Rect> rects);

  /// Show the window without stealing focus from the main window.
  Future<void> showWindow();

  /// Release the native overlay resources before the process exits.
  Future<void> detach();

  /// Runner events: `window_blurred`, `displays_changed`, `scale_changed` and
  /// `window_close_requested`.
  Stream<String> get events;
}

/// The [AssistantWindowPlatform] backed by the runner's
/// `ci.not.rune/assistant_window` method channel.
class AssistantWindowChannel implements AssistantWindowPlatform {
  static const MethodChannel _channel = MethodChannel(
    'ci.not.rune/assistant_window',
  );

  final StreamController<String> _events = StreamController<String>.broadcast();

  AssistantWindowChannel() {
    _channel.setMethodCallHandler((call) async {
      _events.add(call.method);
      return null;
    });
  }

  @override
  Future<List<double>> displayInfo() async {
    final flat = await _channel.invokeMethod<List<Object?>>('display_info');
    return [for (final value in flat ?? const []) (value! as num).toDouble()];
  }

  @override
  Future<void> setRect(Rect rect) => _channel.invokeMethod<void>('set_rect', [
    rect.left,
    rect.top,
    rect.width,
    rect.height,
  ]);

  @override
  Future<void> setInput(List<Rect> rects) =>
      _channel.invokeMethod<void>('set_input', [
        for (final rect in rects) ...[
          rect.left,
          rect.top,
          rect.width,
          rect.height,
        ],
      ]);

  @override
  Future<void> showWindow() => _channel.invokeMethod<void>('show_window');

  @override
  Future<void> detach() => _channel.invokeMethod<void>('detach');

  @override
  Stream<String> get events => _events.stream;
}