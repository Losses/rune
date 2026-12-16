import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../../utils/rune_log.dart';
import 'assistant_display.dart';

/// What the assistant child needs from its native runner: monitor geometry,
/// window placement, the click-through input region, show and detach.
///
/// All rects cross this boundary in logical pixels. [setRect] takes the
/// window's screen rect; [setInput] takes surface-local rects.
abstract class AssistantWindowPlatform {
  /// How the monitor rects from [displayInfo] relate to each other.
  AssistantDesktopSpace get desktopSpace;

  /// Whether the runner moves the window itself during a drag
  /// ([startDrag] / [dragEnded]) instead of Dart sending a rect per delta.
  bool get nativeDrag;

  /// The monitors as a flat list: ten doubles per monitor — geometry x, y, w,
  /// h, work area x, y, w, h, scale, isPrimary — all in logical pixels except
  /// scale itself.
  Future<List<double>> displayInfo();

  /// Place the window at [rect], in logical screen pixels, without focusing it.
  Future<void> setRect(Rect rect);

  /// Restrict pointer input to [rects], in surface-local logical pixels. An
  /// empty list makes the whole window click-through.
  Future<void> setInput(List<Rect> rects);

  /// Begin a runner-driven drag anchored at the last primary press. False when
  /// the button is already up (the drag is over) or a drag is already running.
  Future<bool> startDrag();

  /// The window's final rect after a runner-driven drag, in the same
  /// coordinates as [setRect]. Exactly one per [startDrag] that returned true.
  Stream<Rect> get dragEnded;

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

  @override
  final AssistantDesktopSpace desktopSpace;

  @override
  final bool nativeDrag;

  final StreamController<String> _events = StreamController<String>.broadcast();
  final StreamController<Rect> _dragEnded = StreamController<Rect>.broadcast();

  AssistantWindowChannel({required this.desktopSpace, required this.nativeDrag}) {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'drag_ended') {
        _onDragEnded(call.arguments);
      } else {
        _events.add(call.method);
      }
      return null;
    });
  }

  /// The channel for [platform]: macOS and Linux report one shared logical
  /// space and macOS drags natively; Windows reports per-monitor physical
  /// pixels and keeps the Dart-driven drag.
  factory AssistantWindowChannel.forPlatform(TargetPlatform platform) =>
      switch (platform) {
        TargetPlatform.macOS => AssistantWindowChannel(
          desktopSpace: AssistantDesktopSpace.logical,
          nativeDrag: true,
        ),
        TargetPlatform.linux => AssistantWindowChannel(
          desktopSpace: AssistantDesktopSpace.logical,
          nativeDrag: false,
        ),
        _ => AssistantWindowChannel(
          desktopSpace: AssistantDesktopSpace.physical,
          nativeDrag: false,
        ),
      };

  factory AssistantWindowChannel.forCurrentPlatform() =>
      AssistantWindowChannel.forPlatform(defaultTargetPlatform);

  void _onDragEnded(Object? arguments) {
    if (arguments is List<Object?> &&
        arguments.length >= 4 &&
        arguments.take(4).every((value) => value is num)) {
      final v = [for (final value in arguments.take(4)) (value! as num).toDouble()];
      _dragEnded.add(Rect.fromLTWH(v[0], v[1], v[2], v[3]));
    } else {
      warn$('Dropped a malformed drag_ended: $arguments');
    }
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
  Future<bool> startDrag() async =>
      await _channel.invokeMethod<bool>('start_drag') ?? false;

  @override
  Stream<Rect> get dragEnded => _dragEnded.stream;

  @override
  Future<void> showWindow() => _channel.invokeMethod<void>('show_window');

  @override
  Future<void> detach() => _channel.invokeMethod<void>('detach');

  @override
  Stream<String> get events => _events.stream;
}