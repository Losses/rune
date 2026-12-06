// ignore_for_file: implementation_imports, invalid_use_of_internal_member

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/src/widgets/_window.dart';
import 'package:flutter/src/widgets/_window_linux.dart';
import 'package:flutter/widgets.dart' hide Characters;
import 'package:nativeapi/nativeapi.dart' as native;
import 'package:window_manager/windowing.dart';

import '../../bindings/bindings.dart';
import '../../config/theme.dart';
import '../../constants/configurations.dart';
import '../../constants/settings_manager.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/assistant_layer_shell.dart';
import '../../utils/character.dart';
import '../../utils/locale.dart';
import '../../utils/rune_log.dart';
import 'assistant_announce.dart';
import 'assistant_app.dart';
import 'assistant_bellamy.dart';
import 'assistant_bounds.dart';
import 'assistant_bubble.dart';
import 'assistant_display.dart';
import 'assistant_groove.dart';
import 'assistant_renderer.dart';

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
  final ValueNotifier<BellamySkin> _skin = ValueNotifier(kBellamyClassicSkin);
  List<Rect> _sheepInput = const [];
  CharacterFrameSignal? _maskPose;
  int _maskTick = 0;
  int _maskAt = 0;
  int _maskGeneration = 0;
  AssistantGroove? _groove;
  AssistantAnnouncer? _announcer;
  StreamSubscription? _announceSetting;
  StreamSubscription? _skinSetting;
  StreamSubscription<CharacterFrameSignal>? _commandFrames;
  native.ListenerId? _nativeListener;
  AssistantWindowLayout _layout = assistantWindowLayout(
    characterSize: kAssistantWindowSize,
  );
  bool _announceEnabled = false;

  /// The monitors, cached from a platform-thread read so placement never calls
  /// GDK on the UI isolate. Refreshed on open and when the scale factor changes.
  List<AssistantDisplay> _displays = const [];

  /// Whether the window lives on a compositor overlay layer, and the GtkWindow
  /// pointer the runner places there. Without layer-shell the window falls back
  /// to ordinary toplevel positioning.
  bool _layerShell = false;
  int _layerHandle = 0;

  /// The window top left this class last placed, in native pixels. A layer
  /// surface does not report its position back through the windowing API, so
  /// the moves below read this instead of the window handle.
  Offset? _origin;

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

  /// The outfit the sheep wears; the skin option changes it live.
  ValueListenable<BellamySkin> get skin => _skin;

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

    _skin.value = bellamySkinNamed(
      await $settingsManager.getValue<String>(kAssistantSheepSkinKey),
    );
    _skinSetting = $settingsManager.listenValue<String>(
      kAssistantSheepSkinKey,
      (value) {
        _skin.value = bellamySkinNamed(value);
        final pose = _maskPose;
        if (pose != null) _refreshSheepInput(pose, force: true);
      },
    );

    _layout = assistantWindowLayout(characterSize: kAssistantWindowSize);
    final delegate = _AssistantWindowDelegate(
      onClose: () => unawaited(dispose()),
    );
    // Wayland honours the decoration flag only while the surface is created, so
    // the Linux window has to be born frameless; asking later leaves the
    // compositor's titlebar and border around the overlay.
    final controller = Platform.isLinux
        ? WindowControllerLinux(
            owner:
                WidgetsBinding.instance.windowingOwner as WindowingOwnerLinux,
            delegate: delegate,
            size: _layout.size,
            title: characterName,
            decorated: false,
          )
        : WindowController(
            size: _layout.size,
            title: characterName,
            delegate: delegate,
          );
    _controller = controller;
    if (controller is WindowControllerLinux) {
      // GTK fills an ordinary window with the theme background; only an app
      // paintable window leaves what Flutter does not draw transparent.
      controller.setAppPaintable(true);
      controller.setBackgroundColor(const Color(0x00000000));
    }

    await _refreshDisplays();
    if (controller is WindowControllerLinux) {
      // GTK is main-thread only: place and show the window through the runner,
      // never through nativeapi from this isolate, which would deadlock the
      // platform thread against the raster thread's Wayland commits.
      _layerHandle = controller.windowHandle.address;
      _layerShell = await AssistantLayerShell.attach(_layerHandle);
      _restAtBottomRight();
      _syncInput();
    } else {
      final nativeWindow = nativeWindowOf(controller);
      _nativeWindow = nativeWindow;
      if (nativeWindow != null) {
        _configure(nativeWindow);
        _nativeListener = nativeWindow.addListener(_onNativeEvent);
      }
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
          skin: _skin,
          onSkinChanged: _setSkin,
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

    if (controller is WindowControllerLinux) {
      await AssistantLayerShell.showWindow(_layerHandle);
    } else {
      _nativeWindow?.showInactive();
    }
    await character.show();
  }

  /// Make the window transparent, frameless, always-on-top and skip-taskbar,
  /// and rest it at the bottom right of the display's work area.
  void _configure(native.Window window) {
    window.backgroundColor = const native.Color(r: 0, g: 0, b: 0, a: 0);
    // On Linux the window is born frameless through Flutter's decorated:false.
    // nativeapi's setFrameless would also enable its native shadow, which reserves
    // a 132px gutter around the content and offsets the Flutter child; a transparent
    // compositor overlay must have neither, so the frameless call is skipped there.
    if (!Platform.isLinux) {
      window.setFrameless(true);
    }
    window.isAlwaysOnTop = true;
    window.isVisibleInTaskbar = false;
    // The assistant watches the music; it must not take focus from the main window.
    window.isNonActivating = true;
    _restAtBottomRight();
  }

  void _restAtBottomRight() {
    final display = _primaryDisplay();
    if (display == null) return;
    final area = display.nativeWorkArea;
    final scale = display.scale;
    const margin = 24.0;
    final size = _layout.size * scale;
    final origin = Offset(
      area.left + area.width - size.width - margin * scale,
      area.top + area.height - size.height - margin * scale,
    );
    final clamped = clampRectToArea(origin & size, area);
    _placeWindow(clamped.topLeft, scale);
    _rememberRest(clamped.topLeft, scale);
  }

  /// Read the monitors on the platform thread (Linux) or through nativeapi
  /// (elsewhere) and cache them. The UI isolate never touches GDK directly.
  Future<void> _refreshDisplays() async {
    if (Platform.isLinux) {
      _displays = AssistantDisplay.fromFlat(
        await AssistantLayerShell.displayInfo(),
      );
      return;
    }
    final manager = native.DisplayManager.instance;
    final displays = <AssistantDisplay>[];
    for (final display in manager.getAll()) {
      final geometry = Rect.fromLTWH(
        display.position.x,
        display.position.y,
        display.size.width,
        display.size.height,
      );
      displays.add(
        AssistantDisplay(
          nativeBounds: geometry,
          nativeWorkArea: display.workArea.toRect(),
          scale: display.scaleFactor,
          primary: display.isPrimary,
        ),
      );
      display.dispose();
    }
    _displays = displays;
  }

  AssistantDisplay? _primaryDisplay() {
    for (final display in _displays) {
      if (display.primary) return display;
    }
    return _displays.isEmpty ? null : _displays.first;
  }

  /// The cached monitor containing [point] (a native-pixel window origin), or
  /// the primary when none contains it.
  AssistantDisplay? _displayFor(Offset point) {
    for (final display in _displays) {
      if (display.nativeBounds.contains(point)) return display;
    }
    return _primaryDisplay();
  }

  void _onNativeEvent(native.WindowEvent event) {
    if (_disposed) return;
    if (event is native.WindowBlurredEvent) {
      _bubble.hide();
    } else if (event is native.WindowScaleFactorChangedEvent) {
      unawaited(_refreshDisplays().then((_) => _reclamp()));
    }
  }

  /// Refresh the layout and the input region for the bubble. The window itself
  /// never resizes: it is born at the fixed overlay size, so opening a bubble
  /// cannot rescale the sheep or race the compositor's configure.
  void _onBubbleChanged() {
    if (_disposed) return;
    if (_controller == null) return;
    final hadBubble = _layout.bubbleBox != null;
    _layout = assistantWindowLayout(
      characterSize: kAssistantWindowSize,
      bubbleSize: _bubble.content?.boxSize,
    );
    _syncInput();
    // The character acknowledges its own speech: without a gesture it stands
    // still while the bubble is up and reads as frozen.
    if (!hadBubble && _layout.bubbleBox != null) {
      unawaited(_acknowledgeBubble());
    }
  }

  Future<void> _acknowledgeBubble() async {
    try {
      await _character?.play('Point');
    } on Object catch (error) {
      warn$('Could not queue the assistant bubble gesture: $error');
    }
  }

  /// Follow a command-driven travel: the runtime's place is measured from where
  /// the character rested, and the whole window — the assistant and its bubble —
  /// clamps to the display work area, the same as the drag path.
  void _onCommandFrame(CharacterFrameSignal frame) {
    if (_disposed) return;
    if (!frame.visible) {
      if (_sheepInput.isNotEmpty) {
        _sheepInput = const [];
        _syncInput();
      }
      return;
    }
    _refreshSheepInput(frame);
    final place = (frame.left, frame.top);
    if (place == _lastPlace) return;
    final restCenter = _restCenter;
    final start = _origin;
    if (restCenter == null || start == null) return;
    final display = _displayFor(start);
    if (display == null) return;
    final origin = originForCommandPlace(
      restCenter: restCenter,
      place: Offset(place.$1, place.$2),
      layout: _layout,
      scaleFactor: display.scale,
      area: display.nativeWorkArea,
    );
    _lastPlace = place;
    _placeWindow(origin, display.scale);
  }

  /// Anchor the runtime's (0, 0) to where the character now stands, after a
  /// move the runtime did not drive. [origin] is the window's top left in
  /// native pixels.
  void _rememberRest(Offset origin, double scale) {
    _restCenter =
        (origin + _layout.characterBox.center * scale) / scale;
  }

  /// Tell the compositor which parts of the overlay accept pointer input: the
  /// sheep's own silhouette (click and drag) and, while open, the bubble (pure
  /// interaction). Everything else stays transparent and clicks through.
  void _syncInput() {
    if (!_layerShell) return;
    final canvas = bellamyCanvasInBox(_layout.characterBox);
    final bubble = _layout.bubbleBox;
    unawaited(
      AssistantLayerShell.setInput(_layerHandle, [
        for (final run in _sheepInput) run.shift(canvas.topLeft),
        if (bubble != null) bubble,
      ]),
    );
  }

  /// Rasterize the sheep's silhouette into input runs, a few times a second:
  /// the pose breathes every tick, but the silhouette barely moves between
  /// quarter seconds, and the compositor need not churn its region every frame.
  void _refreshSheepInput(CharacterFrameSignal frame, {bool force = false}) {
    final now = DateTime.now().millisecondsSinceEpoch;
    if (!force && now - _maskAt < 250) return;
    _maskAt = now;
    _maskPose = frame;
    _maskTick += 1;
    final generation = ++_maskGeneration;
    final blocks = bellamySheepBlocks(
      frame,
      tick: _maskTick,
      skin: _skin.value,
    );
    final canvas = bellamyCanvasInBox(_layout.characterBox);
    unawaited(
      bellamySheepInputRects(blocks, canvas, mirrored: frame.facing > 0).then((
        runs,
      ) {
        if (_disposed || generation != _maskGeneration) return;
        _sheepInput = runs;
        _syncInput();
      }),
    );
  }

  /// Put the window's top left at [origin], in native pixels. On a compositor
  /// overlay the runner places the surface by margins in logical pixels; a
  /// plain toplevel takes the position the windowing API accepts.
  void _placeWindow(Offset origin, double scale) {
    _origin = origin;
    if (_layerShell) {
      unawaited(
        AssistantLayerShell.setRect(
          _layerHandle,
          Rect.fromLTWH(
            origin.dx / scale,
            origin.dy / scale,
            _layout.size.width,
            _layout.size.height,
          ),
        ),
      );
      return;
    }
    if (Platform.isLinux) {
      unawaited(
        AssistantLayerShell.moveWindow(
          _layerHandle,
          Offset(origin.dx / scale, origin.dy / scale),
        ),
      );
      return;
    }
    final window = _nativeWindow;
    if (window == null) return;
    window.position = native.Point(x: origin.dx, y: origin.dy);
  }

  /// Move the window by a pointer drag, in logical pixels, clamped so neither
  /// the character nor the bubble leaves the display work area.
  void _dragBy(Offset delta) {
    if (_disposed) return;
    final start = _origin;
    if (start == null) return;
    final display = _displayFor(start);
    final scale = display?.scale ?? 1.0;
    final origin = start + delta * scale;
    if (display == null) {
      _placeWindow(origin, scale);
      _rememberRest(origin, scale);
      return;
    }
    final clamped = clampRectToArea(
      origin & (_layout.size * scale),
      display.nativeWorkArea,
    );
    _placeWindow(clamped.topLeft, scale);
    _rememberRest(clamped.topLeft, scale);
  }

  /// Keep the window inside the work area after a scale change, holding the
  /// character's center.
  void _reclamp() {
    final start = _origin;
    if (start == null) return;
    final display = _displayFor(start);
    if (display == null) return;
    final scale = display.scale;
    final origin = originForCharacterTarget(
      target: start + _layout.characterBox.center * scale,
      layout: _layout,
      scaleFactor: scale,
      area: display.nativeWorkArea,
    );
    _placeWindow(origin, scale);
    _rememberRest(origin, scale);
  }

  void _setAnnounce(bool value) {
    _announceEnabled = value;
    unawaited($settingsManager.setValue(kAssistantAnnounceTrackKey, value));
  }

  void _setSkin(String name) {
    _skin.value = bellamySkinNamed(name);
    unawaited($settingsManager.setValue(kAssistantSheepSkinKey, name));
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
  /// The character plays its exit envelope before the view unmounts, so the
  /// window stays up until the sheep has faded out.
  Future<void> dispose() async {
    if (_disposed) return;
    _disposed = true;
    if ($assistantWindow == this) $assistantWindow = null;

    _bubble.hide();
    _bubble.removeListener(_onBubbleChanged);
    _groove?.dispose();
    _announcer?.dispose();
    _announceSetting?.cancel();
    _skinSetting?.cancel();
    _commandFrames?.cancel();
    final nativeWindow = _nativeWindow;
    final listener = _nativeListener;
    if (nativeWindow != null && listener != null) {
      nativeWindow.removeListener(listener);
    }

    final character = _character;
    _character = null;
    final controller = _controller;
    _controller = null;
    _nativeWindow = null;
    try {
      await character?.hide();
      // Let the exit envelope land (the Hide event travels back over the
      // signal stream) before the view unmounts and the window goes away.
      await Future<void>.delayed(
        kAssistantPresenceDuration + const Duration(milliseconds: 40),
      );
      await Characters().unload(_characterName);
    } on Object catch (error) {
      warn$('Could not unload the desktop assistant: $error');
    }
    // Drop the side view and let the tree unmount it before the controller
    // destroys the native window at the end.
    $assistantWindowHost.detach();
    await WidgetsBinding.instance.endOfFrame;
    _bubble.dispose();
    _skin.dispose();
    // Destroy the overlay role before the window: GDK destroys the surface on
    // destroy without an unmap first, and a surface destroyed before its role
    // object is a protocol error that kills the whole Wayland connection.
    if (_layerShell) {
      await AssistantLayerShell.detach(_layerHandle);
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
