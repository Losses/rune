import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart' show Colors;
import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart'
    show
        CharacterCommand,
        CharacterCommandPlay,
        CharacterCommandResponse,
        CharacterEvent,
        CharacterEventHide,
        CharacterEventShow,
        CharacterFrameSignal,
        CharacterState,
        CharacterStatusResponse,
        Uint64;
import '../../config/theme.dart';
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import 'assistant_app.dart';
import 'assistant_bellamy.dart';
import 'assistant_bounds.dart';
import 'assistant_bubble.dart';
import 'assistant_display.dart';
import 'assistant_ipc.dart';
import 'assistant_playback.dart';
import 'assistant_renderer.dart';
import 'assistant_window_channel.dart';

/// Boot the `--assistant-window` child process: read protocol lines from the
/// main process on stdin until it closes, then exit so a crashed parent never
/// leaves an orphan overlay behind.
Future<void> runAssistantWindowProcess() async {
  final process = AssistantWindowProcess(platform: AssistantWindowChannel());
  stdin
      .transform(utf8.decoder)
      .transform(const LineSplitter())
      .listen(
        process.handleLine,
        onDone: process.handleEof,
        onError: (Object _) => process.handleEof(),
        cancelOnError: true,
      );
}

/// The assistant child's whole life: one overlay window driven by the main
/// process's protocol lines, with no Rust hub of its own.
///
/// The main process owns the character runtime, the settings, the playback
/// state and the announcer; this class renders what they forward. Frames arrive
/// as [AssistantFrameMessage]s and feed a [Character] built from local streams,
/// so the renderer, the bubbles and the pointer handling work exactly as they
/// do in the main window. Everything the user does here — transport presses,
/// the heart, the options bubble, a drag — travels back over stdout.
class AssistantWindowProcess {
  final AssistantWindowPlatform platform;

  /// Write one encoded protocol line to the main process.
  final void Function(String line) sendLine;
  final void Function(int code) exitProcess;
  final Future<void> Function(Duration duration) delay;
  final void Function(Widget widget) runWidget;

  AssistantWindowProcess({
    required this.platform,
    void Function(String line)? sendLine,
    void Function(int code)? exitProcess,
    Future<void> Function(Duration duration)? delay,
    void Function(Widget widget)? runWidget,
  }) : sendLine = sendLine ?? stdout.writeln,
       exitProcess = exitProcess ?? exit,
       delay = delay ?? Future<void>.delayed,
       runWidget = runWidget ?? runApp;

  final AssistantBubbleController _bubble = AssistantBubbleController();
  final ValueNotifier<BellamySkin> _skin = ValueNotifier(kBellamyClassicSkin);
  final StreamController<CharacterFrameSignal> _frames =
      StreamController<CharacterFrameSignal>.broadcast();
  final StreamController<CharacterEvent> _events =
      StreamController<CharacterEvent>.broadcast();
  late final AssistantPlaybackModel _playback = AssistantPlaybackModel(
    onPlayPause: () => _send(
      const AssistantPlaybackActionMessage(
        action: AssistantPlaybackAction.playPause,
      ),
    ),
    onPrevious: () => _send(
      const AssistantPlaybackActionMessage(
        action: AssistantPlaybackAction.previous,
      ),
    ),
    onNext: () => _send(
      const AssistantPlaybackActionMessage(action: AssistantPlaybackAction.next),
    ),
    onMode: (mode) => _send(
      AssistantPlaybackActionMessage(
        action: AssistantPlaybackAction.mode,
        mode: mode,
      ),
    ),
    onToggleLiked: (liked) => _send(AssistantToggleLikedMessage(liked: liked)),
  );

  Character? _character;
  String _characterName = 'Bellamy';
  CharacterFrameSignal? _lastFrame;
  int _requestId = 0;
  bool _initialized = false;
  bool _shuttingDown = false;
  bool _announceEnabled = false;
  Locale _locale = const Locale('en');
  Brightness _brightness = Brightness.light;
  StreamSubscription<String>? _platformEvents;

  AssistantWindowLayout _layout = assistantWindowLayout(
    characterSize: kAssistantWindowSize,
  );
  List<AssistantDisplay> _displays = const [];
  Offset? _origin;
  Offset? _restCenter;
  (double, double)? _lastPlace;
  List<Rect> _sheepInput = const [];
  int _maskAt = 0;
  int _maskGeneration = 0;

  /// Feed one stdin line. Noise and unknown messages are dropped.
  void handleLine(String line) {
    if (_shuttingDown) return;
    final json = decodeAssistantIpcLine(line);
    if (json == null) return;
    final message = AssistantHostMessage.fromJson(json);
    if (message == null) return;
    switch (message) {
      case AssistantInitMessage():
        unawaited(_init(message));
      case AssistantFrameMessage():
        _onFrame(message);
      case AssistantCharacterEventMessage():
        _events.add(
          message.kind == AssistantCharacterEventKind.show
              ? const CharacterEventShow()
              : const CharacterEventHide(),
        );
      case AssistantPlaybackMessage():
        _playback.update(message.playback);
      case AssistantBubbleDialogueMessage():
        _onDialogue(message.text);
      case AssistantSettingsMessage():
        _onSettings(message);
      case AssistantThemeMessage():
        _applyTheme(message.theme);
        if (message.locale != null) _locale = message.locale!.toLocale();
        if (_initialized) _mount();
      case AssistantShutdownMessage():
        unawaited(_shutdown());
    }
  }

  /// The main process closed our stdin (it exited or crashed): leave at once,
  /// without the exit animation, so no orphan overlay outlives it.
  void handleEof() {
    if (_shuttingDown) return;
    _shuttingDown = true;
    exitProcess(0);
  }

  Future<void> _init(AssistantInitMessage message) async {
    if (_initialized) return;
    _characterName = message.characterName;
    _skin.value = bellamySkinNamed(message.skin);
    _announceEnabled = message.announceEnabled;
    _locale = message.locale.toLocale();
    _applyTheme(message.theme);
    _playback.update(message.playback);
    _character = Character.withStreams(
      _characterName,
      send: _sendCommand,
      status: _readStatus,
      events: _events.stream,
      frames: _frames.stream,
    );
    _bubble.addListener(_onBubbleChanged);
    _platformEvents = platform.events.listen(_onPlatformEvent);
    _initialized = true;

    await _refreshDisplays();
    _restAtBottomRight();
    _syncInput();
    _mount();
    await platform.showWindow();
    _send(const AssistantReadyMessage());
  }

  void _onFrame(AssistantFrameMessage message) {
    final character = _character;
    if (character == null) return;
    final frame = CharacterFrameSignal(
      character: _characterName,
      x: 0,
      y: 0,
      hx: 0,
      hy: 0,
      flags: 0,
      ears: const [],
      spin: 0,
      left: message.left,
      top: message.top,
      facing: message.facing,
      state: CharacterState.idle,
      visible: message.visible,
      idleOn: true,
      blocks: message.blocks,
      jumps: message.jumps,
    );
    _lastFrame = frame;
    _frames.add(frame);
    _onCommandFrame(frame);
  }

  void _onDialogue(String text) {
    if (text.isEmpty) {
      if (_bubble.content is AssistantDialogueBubble) _bubble.hide();
      return;
    }
    _bubble.show(AssistantDialogueBubble(text));
  }

  void _onSettings(AssistantSettingsMessage message) {
    if (message.skin != null) {
      _skin.value = bellamySkinNamed(message.skin);
      _maskAt = 0;
    }
    if (message.announceEnabled != null) {
      _announceEnabled = message.announceEnabled!;
    }
  }

  void _applyTheme(AssistantIpcTheme theme) {
    _brightness = theme.brightness;
    final accent = theme.accentColor;
    if (accent != null) {
      appTheme.updateThemeColor(Color(accent));
    } else {
      // The default accent reads the platform on Windows; the child must not
      // call native APIs the main process did not forward.
      appTheme.color = Colors.blue;
    }
  }

  void _mount() {
    final character = _character;
    if (character == null) return;
    runWidget(
      AssistantApp(
        character: character,
        bubble: _bubble,
        playback: _playback,
        characterSize: kAssistantWindowSize,
        locale: _locale,
        brightness: _brightness,
        onDrag: _dragBy,
        announceEnabled: () => _announceEnabled,
        onAnnounceChanged: (value) {
          _announceEnabled = value;
          _send(AssistantSetAnnounceMessage(enabled: value));
        },
        skin: _skin,
        onSkinChanged: (name) {
          final next = bellamySkinNamed(name);
          _skin.value = next;
          _maskAt = 0;
          _send(AssistantSetSkinMessage(skin: next.name));
        },
      ),
    );
  }

  /// The character's commands never reach a Rust hub here: an animation
  /// request travels to the main process, which queues it on the real runtime;
  /// everything else is answered locally.
  Future<CharacterCommandResponse> _sendCommand(CharacterCommand command) async {
    if (command is CharacterCommandPlay) {
      _send(AssistantPlayAnimationMessage(animation: command.animation));
      return CharacterCommandResponse(
        character: _characterName,
        requestId: Uint64.fromBigInt(BigInt.from(++_requestId)),
      );
    }
    return CharacterCommandResponse(character: _characterName);
  }

  Future<CharacterStatusResponse> _readStatus() async {
    final frame = _lastFrame;
    return CharacterStatusResponse(
      character: _characterName,
      visible: frame?.visible ?? false,
      left: frame?.left ?? 0,
      top: frame?.top ?? 0,
      idleOn: true,
      state: CharacterState.idle,
      queuedIds: const [],
      animations: const [],
    );
  }

  void _send(AssistantChildMessage message) {
    sendLine(encodeAssistantIpcLine(message.toJson()));
  }

  void _onPlatformEvent(String event) {
    if (_shuttingDown) return;
    switch (event) {
      case 'window_blurred':
        _bubble.hide();
      case 'displays_changed' || 'scale_changed':
        unawaited(_refreshDisplays().then((_) => _reclamp()));
      case 'window_close_requested':
        _send(const AssistantClosedMessage());
        unawaited(_shutdown());
    }
  }

  /// Play the exit envelope, release the native overlay and leave cleanly.
  Future<void> _shutdown() async {
    if (_shuttingDown) return;
    _shuttingDown = true;
    _platformEvents?.cancel();
    _bubble.hide();
    _events.add(const CharacterEventHide());
    await delay(
      kAssistantPresenceDuration + const Duration(milliseconds: 40),
    );
    try {
      await platform.detach();
    } on Object catch (error) {
      warn$('Could not detach the assistant overlay: $error');
    }
    exitProcess(0);
  }

  Future<void> _refreshDisplays() async {
    try {
      _displays = AssistantDisplay.fromFlat(await platform.displayInfo());
    } on Object catch (error) {
      warn$('Could not read the assistant displays: $error');
    }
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

  /// Refresh the layout and the input region for the bubble. The window itself
  /// never resizes: it is born at the fixed overlay size, so opening a bubble
  /// cannot rescale the sheep or race the compositor's configure.
  void _onBubbleChanged() {
    if (_shuttingDown) return;
    _layout = assistantWindowLayout(
      characterSize: kAssistantWindowSize,
      bubbleSize: _bubble.content?.boxSize,
    );
    _syncInput();
  }

  /// Follow a command-driven travel: the runtime's place is measured from where
  /// the character rested, and the whole window — the assistant and its bubble —
  /// clamps to the display work area, the same as the drag path.
  void _onCommandFrame(CharacterFrameSignal frame) {
    if (_shuttingDown) return;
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
    _restCenter = (origin + _layout.characterBox.center * scale) / scale;
  }

  /// Tell the compositor which parts of the overlay accept pointer input: the
  /// sheep's own silhouette (click and drag) and, while open, the bubble (pure
  /// interaction). Everything else stays transparent and clicks through.
  void _syncInput() {
    final canvas = bellamyCanvasInBox(_layout.characterBox);
    final bubble = _layout.bubbleBox;
    unawaited(
      platform.setInput([
        for (final run in _sheepInput) run.shift(canvas.topLeft),
        if (bubble != null) bubble,
      ]),
    );
  }

  /// Rasterize the sheep's silhouette into input runs, a few times a second:
  /// the pose breathes every tick, but the silhouette barely moves between
  /// quarter seconds, and the compositor need not churn its region every frame.
  void _refreshSheepInput(CharacterFrameSignal frame, {bool force = false}) {
    if (frame.blocks.isEmpty) return;
    final now = DateTime.now().millisecondsSinceEpoch;
    if (!force && now - _maskAt < 250) return;
    _maskAt = now;
    final generation = ++_maskGeneration;
    final canvas = bellamyCanvasInBox(_layout.characterBox);
    unawaited(
      bellamySheepInputRects(
        Float32List.fromList(frame.blocks),
        canvas,
        mirrored: frame.facing > 0,
      ).then((runs) {
        if (_shuttingDown || generation != _maskGeneration) return;
        _sheepInput = runs;
        _syncInput();
      }),
    );
  }

  /// Put the window's top left at [origin], in native pixels. The runner takes
  /// logical screen pixels, so the scale converts back on the way out.
  void _placeWindow(Offset origin, double scale) {
    _origin = origin;
    unawaited(
      platform.setRect(
        Rect.fromLTWH(
          origin.dx / scale,
          origin.dy / scale,
          _layout.size.width,
          _layout.size.height,
        ),
      ),
    );
  }

  /// Move the window by a pointer drag, in logical pixels, clamped so neither
  /// the character nor the bubble leaves the display work area.
  void _dragBy(Offset delta) {
    if (_shuttingDown) return;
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
}