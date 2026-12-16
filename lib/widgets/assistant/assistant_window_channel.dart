import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../../utils/rune_log.dart';
import 'assistant_display.dart';

/// A runner-driven drag's end: the window's final [rect] and the [dragId] of
/// the [AssistantWindowPlatform.startDrag] it answers.
class AssistantDragEnd {
  /// The window's final rect, in the same coordinates as
  /// [AssistantWindowPlatform.setRect].
  final Rect rect;

  /// The id the drag was started with; null when the runner did not echo one.
  final int? dragId;

  /// A drag end at [rect] for the drag [dragId].
  const AssistantDragEnd(this.rect, {this.dragId});
}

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

  /// Begin a runner-driven drag anchored at the last primary press, tagged with
  /// [dragId]. False when the button is already up (the drag is over) or a
  /// drag is already running.
  Future<bool> startDrag(int dragId);

  /// End a runner-driven drag that never reported its end, and return where the
  /// window stands, in the same coordinates as [setRect]. Null when the runner
  /// is too old to know `cancel_drag`.
  Future<Rect?> cancelDrag();

  /// The window's final rect after a runner-driven drag, with the id of its
  /// [startDrag]. Exactly one per [startDrag] that returned true, unless
  /// [cancelDrag] ended it first.
  Stream<AssistantDragEnd> get dragEnded;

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
  final StreamController<AssistantDragEnd> _dragEnded =
      StreamController<AssistantDragEnd>.broadcast();

  /// A channel for a runner in [desktopSpace], with [nativeDrag] telling
  /// whether it moves the window itself during a drag.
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

  /// The channel for the platform this process runs on.
  factory AssistantWindowChannel.forCurrentPlatform() =>
      AssistantWindowChannel.forPlatform(defaultTargetPlatform);

  static Rect? _parseRect(Object? arguments) {
    if (arguments is List<Object?> &&
        arguments.length >= 4 &&
        arguments.take(4).every((value) => value is num)) {
      final v = [for (final value in arguments.take(4)) (value! as num).toDouble()];
      return Rect.fromLTWH(v[0], v[1], v[2], v[3]);
    }
    return null;
  }

  void _onDragEnded(Object? arguments) {
    final rect = _parseRect(arguments);
    if (rect != null) {
      final list = arguments! as List<Object?>;
      final id = list.length >= 5 && list[4] is num
          ? (list[4]! as num).toInt()
          : null;
      _dragEnded.add(AssistantDragEnd(rect, dragId: id));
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
  Future<bool> startDrag(int dragId) async =>
      await _channel.invokeMethod<bool>('start_drag', [dragId]) ?? false;

  @override
  Future<Rect?> cancelDrag() async {
    try {
      return _parseRect(await _channel.invokeMethod<Object?>('cancel_drag'));
    } on MissingPluginException {
      return null;
    }
  }

  @override
  Stream<AssistantDragEnd> get dragEnded => _dragEnded.stream;

  @override
  Future<void> showWindow() => _channel.invokeMethod<void>('show_window');

  @override
  Future<void> detach() => _channel.invokeMethod<void>('detach');

  @override
  Stream<String> get events => _events.stream;
}