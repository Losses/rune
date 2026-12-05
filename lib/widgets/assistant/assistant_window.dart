// ignore_for_file: implementation_imports, invalid_use_of_internal_member

import 'dart:async';

import 'package:flutter/src/widgets/_window.dart';
import 'package:flutter/widgets.dart' hide Characters;
import 'package:nativeapi/nativeapi.dart' as native;
import 'package:window_manager/windowing.dart';

import '../../bindings/bindings.dart';
import '../../config/theme.dart';
import '../../constants/configurations.dart';
import '../../constants/settings_manager.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import '../../utils/locale.dart';
import '../../utils/rune_log.dart';
import 'assistant_announce.dart';
import 'assistant_app.dart';
import 'assistant_bounds.dart';
import 'assistant_bubble.dart';
import 'assistant_groove.dart';

/// The desktop assistant window the app opened, if any. The app keeps it here so a
/// later package can dismiss it or attach its pointer and focus listeners.
AssistantWindow? $assistantWindow;

/// Holds the assistant window's [Window] widget so the main app can render it as a
/// side view of its own root tree.
///
/// Flutter's binding has a single root element: a second `runWidget`/`runApp`
/// call replaces the first tree and detaches its view, so the assistant window must
/// join the main window's tree through a [ViewAnchor] instead of booting its own
/// root. The main app listens to this host and mounts [window] in the anchor's
/// view slot; the assistant window sets it on open and clears it on dispose.
class AssistantWindowHost extends ChangeNotifier {
  Widget? _window;

  /// The assistant window's widget to render beside the main window, or null.
  Widget? get window => _window;

  /// Mount [window] as the assistant's side view.
  void attach(Widget window) {
    _window = window;
    notifyListeners();
  }

  /// Drop the assistant's side view from the tree.
  void detach() {
    if (_window == null) return;
    _window = null;
    notifyListeners();
  }
}

/// The host the main app's root [ViewAnchor] reads to show the assistant window.
final AssistantWindowHost $assistantWindowHost = AssistantWindowHost();

/// Open the desktop assistant window on a desktop that can show a second window.
/// Does nothing on the kiosk's headless Linux or off desktop. [status] is the
/// main window's playback provider, shared so the assistant reads the same track.
Future<void> openAssistantWindow({
  required PlaybackStatusProvider status,
  String characterName = 'Bellamy',
}) async {
  if ($assistantWindow != null) return;
  $assistantWindow = await AssistantWindow.open(
    status: status,
    characterName: characterName,
  );
}

/// The content size of the assistant window, in logical pixels. The sheep's canvas
/// (see kBellamyCanvasWidth) is drawn into this box; the window itself is transparent
/// around it.
const Size kAssistantWindowSize = Size(240, 220);

/// The transparent, frameless, always-on-top window the desktop assistant lives in.
///
/// It is a second Flutter window beside the main Rune window, created through
/// Flutter's experimental multi-window API and configured through nativeapi
/// (window_manager 0.7.2). The native window is frameless, kept above other
/// windows, left out of the taskbar, and given a fully transparent background so
/// only the sheep shows. It does not activate on show, so it never steals focus
/// from the main window.
///
/// The window hosts the character and its bubble together, sized by
/// [AssistantWindowLayout]. A click toggles the now-playing card, a double click the
/// options, a drag moves the window (clamped to the display work area), and a
/// lost focus hides the bubble. A command-driven travel (MoveTo) moves the
/// window with the character, clamped the same way. The groove dances to the
/// visualizer's music and the announcer speaks each new track while the announce
/// setting is on.
class AssistantWindow {
  WindowController? _controller;
  native.Window? _nativeWindow;
  Character? _character;
  String _characterName = 'Bellamy';
  bool _disposed = false;

  final AssistantBubbleController _bubble = AssistantBubbleController();
  AssistantGroove? _groove;
  AssistantAnnouncer? _announcer;
  StreamSubscription? _announceSetting;
  StreamSubscription<CharacterFrameSignal>? _commandFrames;
  native.ListenerId? _nativeListener;
  AssistantWindowLayout _layout = assistantWindowLayout(
    characterSize: kAssistantWindowSize,
  );
  bool _announceEnabled = false;

  /// The screen point, in logical pixels, where the character rested when the
  /// window opened. The runtime's place starts at (0, 0) and is measured from
  /// here; moves the runtime did not drive (drag, clamping) re-anchor it.
  Offset? _restCenter;
  (double, double)? _lastPlace;

  /// The Flutter window controller backing the assistant window, once opened.
  WindowController? get controller => _controller;

  /// The native window backing the assistant window, once opened.
  native.Window? get nativeWindow => _nativeWindow;

  /// The character the window draws, once loaded.
  Character? get character => _character;

  /// The bubble the assistant shows, if any.
  AssistantBubbleController get bubble => _bubble;

  /// Whether the assistant announces track changes right now.
  bool get announceEnabled => _announceEnabled;

  /// Whether the window is open.
  bool get isOpen => _controller != null && !_disposed;

  /// Bring up the assistant window and load [characterName] into it.
  ///
  /// Returns the opened window, or null when the platform cannot create a
  /// second window (the kiosk's headless Linux, or a platform without the
  /// windowing API). A failure here is logged and leaves the app running.
  static Future<AssistantWindow?> open({
    required PlaybackStatusProvider status,
    String characterName = 'Bellamy',
  }) async {
    final window = AssistantWindow._();
    try {
      await window._open(status, characterName);
      return window;
    } on Object catch (error) {
      warn$('Could not open the desktop assistant window: $error');
      await window.dispose();
      return null;
    }
  }

  AssistantWindow._();

  Future<void> _open(
    PlaybackStatusProvider status,
    String characterName,
  ) async {
    _characterName = characterName;
    final character = await Characters().load(characterName);
    _character = character;

    _announceEnabled =
        await $settingsManager.getValue<bool>(kAssistantAnnounceTrackKey) ?? false;
    _announceSetting = $settingsManager.listenValue<bool>(
      kAssistantAnnounceTrackKey,
      (value) => _announceEnabled = value ?? false,
    );

    _layout = assistantWindowLayout(characterSize: kAssistantWindowSize);
    final controller = WindowController(
      size: _layout.size,
      title: characterName,
      delegate: _AssistantWindowDelegate(onClose: () => unawaited(dispose())),
    );
    _controller = controller;

    final nativeWindow = nativeWindowOf(controller);
    _nativeWindow = nativeWindow;
    if (nativeWindow != null) {
      _configure(nativeWindow);
      _nativeListener = nativeWindow.addListener(_onNativeEvent);
    }

    _bubble.addListener(_onBubbleChanged);
    _commandFrames = character.frames.listen(_onCommandFrame);

    final locale = _assistantLocale();
    $assistantWindowHost.attach(
      Window(
        controller: controller,
        child: AssistantApp(
          character: character,
          bubble: _bubble,
          status: status,
          characterSize: kAssistantWindowSize,
          locale: locale,
          onDrag: _dragBy,
          announceEnabled: () => _announceEnabled,
          onAnnounceChanged: _setAnnounce,
        ),
      ),
    );

    _groove = AssistantGroove(character: character);
    _announcer = AssistantAnnouncer(
      character: character,
      status: status,
      bubble: _bubble,
      enabled: () => _announceEnabled,
      l10n: () => lookupAppLocalizations(locale),
    );

    nativeWindow?.showInactive();
    await character.show();
  }

  /// Make the window transparent, frameless, always-on-top and skip-taskbar,
  /// and rest it at the bottom right of the display's work area.
  void _configure(native.Window window) {
    window.backgroundColor = const native.Color(r: 0, g: 0, b: 0, a: 0);
    window.setFrameless(true);
    window.isAlwaysOnTop = true;
    window.isVisibleInTaskbar = false;
    // The assistant watches the music; it must not take focus from the main window.
    window.isNonActivating = true;
    _restAtBottomRight(window);
  }

  void _restAtBottomRight(native.Window window) {
    final display = _displayFor(window);
    if (display == null) return;
    final area = display.workArea;
    final scale = display.scaleFactor;
    const margin = 24.0;
    final size = _layout.size * scale;
    final origin = Offset(
      area.x + area.width - size.width - margin * scale,
      area.y + area.height - size.height - margin * scale,
    );
    final clamped = clampRectToArea(origin & size, area.toRect());
    window.position = native.Point(x: clamped.left, y: clamped.top);
    _rememberRest(window, scale);
    display.dispose();
  }

  void _onNativeEvent(native.WindowEvent event) {
    if (_disposed) return;
    if (event is native.WindowBlurredEvent) {
      _bubble.hide();
    } else if (event is native.WindowScaleFactorChangedEvent) {
      _reclamp();
    }
  }

  /// Grow or shrink the window for the bubble, keeping the character where it
  /// stood and the whole window inside the display work area.
  void _onBubbleChanged() {
    if (_disposed) return;
    final controller = _controller;
    if (controller == null) return;
    final oldLayout = _layout;
    final newLayout = assistantWindowLayout(
      characterSize: kAssistantWindowSize,
      bubbleSize: _bubble.content?.boxSize,
    );
    _layout = newLayout;
    controller.setSize(newLayout.size);

    final window = _nativeWindow;
    if (window == null) return;
    final display = _displayFor(window);
    if (display == null) return;
    final scale = display.scaleFactor;
    final area = display.workArea.toRect();
    final origin = originForLayoutChange(
      oldOrigin: window.position.toOffset(),
      oldLayout: oldLayout,
      newLayout: newLayout,
      scaleFactor: scale,
    );
    final clamped = clampRectToArea(origin & (newLayout.size * scale), area);
    window.position = native.Point(x: clamped.left, y: clamped.top);
    _rememberRest(window, scale);
    display.dispose();
  }

  /// Follow a command-driven travel: the runtime's place is measured from where
  /// the character rested, and the whole window — the assistant and its bubble —
  /// clamps to the display work area, the same as the drag path.
  void _onCommandFrame(CharacterFrameSignal frame) {
    if (_disposed || !frame.visible) return;
    final place = (frame.left, frame.top);
    if (place == _lastPlace) return;
    final window = _nativeWindow;
    final restCenter = _restCenter;
    if (window == null || restCenter == null) return;
    final display = _displayFor(window);
    if (display == null) return;
    final origin = originForCommandPlace(
      restCenter: restCenter,
      place: Offset(place.$1, place.$2),
      layout: _layout,
      scaleFactor: display.scaleFactor,
      area: display.workArea.toRect(),
    );
    _lastPlace = place;
    window.position = native.Point(x: origin.dx, y: origin.dy);
    display.dispose();
  }

  /// Anchor the runtime's (0, 0) to where the character now stands, after a
  /// move the runtime did not drive.
  void _rememberRest(native.Window window, double scale) {
    _restCenter =
        (window.position.toOffset() + _layout.characterBox.center * scale) /
        scale;
  }

  /// Move the window by a pointer drag, in logical pixels, clamped so neither
  /// the character nor the bubble leaves the display work area.
  void _dragBy(Offset delta) {
    if (_disposed) return;
    final window = _nativeWindow;
    if (window == null) return;
    final display = _displayFor(window);
    final scale = display?.scaleFactor ?? 1.0;
    final origin = window.position.toOffset() + delta * scale;
    if (display == null) {
      window.position = native.Point(x: origin.dx, y: origin.dy);
      _rememberRest(window, scale);
      return;
    }
    final clamped = clampRectToArea(
      origin & (_layout.size * scale),
      display.workArea.toRect(),
    );
    window.position = native.Point(x: clamped.left, y: clamped.top);
    _rememberRest(window, scale);
    display.dispose();
  }

  /// Keep the window inside the work area after a scale change, holding the
  /// character's center.
  void _reclamp() {
    final window = _nativeWindow;
    if (window == null) return;
    final display = _displayFor(window);
    if (display == null) return;
    final scale = display.scaleFactor;
    final origin = originForCharacterTarget(
      target: window.position.toOffset() + _layout.characterBox.center * scale,
      layout: _layout,
      scaleFactor: scale,
      area: display.workArea.toRect(),
    );
    window.position = native.Point(x: origin.dx, y: origin.dy);
    _rememberRest(window, scale);
    display.dispose();
  }

  void _setAnnounce(bool value) {
    _announceEnabled = value;
    unawaited($settingsManager.setValue(kAssistantAnnounceTrackKey, value));
  }

  /// The display the window sits on, or the primary when none contains it.
  /// The caller owns the returned handle and must dispose it.
  native.Display? _displayFor(native.Window window) {
    final manager = native.DisplayManager.instance;
    final origin = window.position;
    final point = Offset(origin.x, origin.y);
    native.Display? match;
    for (final display in manager.getAll()) {
      final bounds = Rect.fromLTWH(
        display.position.x,
        display.position.y,
        display.size.width,
        display.size.height,
      );
      if (match == null && bounds.contains(point)) {
        match = display;
      } else {
        display.dispose();
      }
    }
    return match ?? manager.getPrimary();
  }

  Locale _assistantLocale() {
    final override = resolveAppLocaleOverride(
      appTheme.locale,
      AppLocalizations.supportedLocales,
    );
    return override ??
        resolveAppLocale(
          WidgetsBinding.instance.platformDispatcher.locales,
          AppLocalizations.supportedLocales,
        );
  }

  /// Close the window and unload the character. Safe to call more than once.
  Future<void> dispose() async {
    if (_disposed) return;
    _disposed = true;
    if ($assistantWindow == this) $assistantWindow = null;
    // Drop the side view first; the awaits below let the tree unmount it before
    // the controller destroys the native window at the end.
    $assistantWindowHost.detach();

    _bubble.removeListener(_onBubbleChanged);
    _groove?.dispose();
    _announcer?.dispose();
    _announceSetting?.cancel();
    _commandFrames?.cancel();
    final nativeWindow = _nativeWindow;
    final listener = _nativeListener;
    if (nativeWindow != null && listener != null) {
      nativeWindow.removeListener(listener);
    }
    _bubble.dispose();

    final character = _character;
    _character = null;
    final controller = _controller;
    _controller = null;
    _nativeWindow = null;
    try {
      await character?.hide();
      await Characters().unload(_characterName);
    } on Object catch (error) {
      warn$('Could not unload the desktop assistant: $error');
    }
    controller?.destroy();
  }
}

/// The assistant window's lifecycle delegate. Closing the assistant window dismisses the
/// assistant and releases its groove, announcer and bubble.
class _AssistantWindowDelegate extends WindowControllerDelegate {
  final void Function() onClose;

  _AssistantWindowDelegate({required this.onClose});

  @override
  void onWindowCloseRequested(WindowController controller) {
    onClose();
  }
}

extension on native.Rectangle {
  Rect toRect() => Rect.fromLTWH(x, y, width, height);
}

extension on native.Point {
  Offset toOffset() => Offset(x, y);
}
