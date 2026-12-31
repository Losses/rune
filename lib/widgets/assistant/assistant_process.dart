import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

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
import 'assistant_cast.dart';
import 'assistant_display.dart';
import 'assistant_figure.dart';
import 'assistant_hand_worker.dart';
import 'assistant_ipc.dart';
import 'assistant_hawkin.dart';
import 'assistant_playback.dart';
import 'assistant_renderer.dart';
import 'assistant_window_channel.dart';

/// How long a runner-driven drag may run without its `drag_ended` before Dart
/// gives the window back to the command frames.
const Duration kAssistantDragWatchdog = Duration(seconds: 2);

/// How long Dart waits for the runner's answer to `start_drag` before it falls
/// back to pointer deltas.
const Duration kAssistantDragStartTimeout = Duration(seconds: 1);

enum _Drag {
  idle,

  /// `start_drag` is in flight.
  pendingNative,

  /// The runner moves the window; Dart sends no `set_rect`.
  native,

  /// Dart moves the window by pointer deltas.
  legacy,
}

/// Boot the `--assistant-window` child process: read protocol lines from the
/// main process on stdin until it closes, then exit so a crashed parent never
/// leaves an orphan overlay behind.
Future<void> runAssistantWindowProcess() async {
  final process = AssistantWindowProcess(
    platform: AssistantWindowChannel.forCurrentPlatform(),
  );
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

  /// Makes the puppet of the hand; the native one by default.
  final HandDancer Function()? createHand;

  AssistantWindowProcess({
    required this.platform,
    void Function(String line)? sendLine,
    void Function(int code)? exitProcess,
    Future<void> Function(Duration duration)? delay,
    void Function(Widget widget)? runWidget,
    this.createHand,
  }) : sendLine = sendLine ?? stdout.writeln,
       exitProcess = exitProcess ?? exit,
       delay = delay ?? Future<void>.delayed,
       runWidget = runWidget ?? runApp;

  final AssistantBubbleController _bubble = AssistantBubbleController();
  final ValueNotifier<AssistantSkin> _skin = ValueNotifier(kBellamyClassicSkin);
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
      const AssistantPlaybackActionMessage(
        action: AssistantPlaybackAction.next,
      ),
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
  AssistantCharacter _cast = kBellamyCharacter;
  CharacterFrameSignal? _lastFrame;
  int _requestId = 0;
  bool _initialized = false;
  bool _shuttingDown = false;
  bool _announceEnabled = false;
  Locale _locale = const Locale('en');
  Brightness _brightness = Brightness.light;
  StreamSubscription<String>? _platformEvents;
  StreamSubscription<AssistantDragEnd>? _dragEndedSub;
  _Drag _drag = _Drag.idle;
  int _dragGeneration = 0;

  /// Counts every Dart write of the window position, even one that clamps back
  /// to the same origin, so a stale runner rect can be told from a fresh place.
  int _placementRevision = 0;
  int _nextDragId = 0;

  /// The id of the native drag the runner may still report an end for.
  int? _activeDragId;

  /// Pointer movement that arrived while `start_drag` was in flight, replayed
  /// as deltas if the runner turns out not to drag natively.
  Offset _pendingDragDelta = Offset.zero;

  /// The command place that arrived while `start_drag` was in flight.
  (double, double)? _deferredPlace;
  bool _reclampPending = false;
  bool _panEnded = true;

  // Input-region presence: the silhouette mask is cut to the pixels the sheep
  // drew a quarter second ago, so while it fades in or out, or turns around,
  // the whole character box takes input instead.
  bool _wasVisible = false;
  bool _presenceFull = false;
  bool _turnFull = false;
  int? _lastFacing;
  int _presenceGeneration = 0;

  AssistantFigure _figure = BellamyFigure();
  late AssistantWindowLayout _layout = _layOut();
  List<AssistantDisplay> _displays = const [];
  Offset? _origin;
  Offset? _restCenter;
  (double, double)? _lastPlace;
  List<Rect> _figureInput = const [];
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
      case AssistantMusicMessage():
        final age = DateTime.now().microsecondsSinceEpoch - message.heardAt;
        _figure.hear(message.signal, age: age / Duration.microsecondsPerSecond);
      case AssistantCharacterEventMessage():
        _events.add(
          message.kind == AssistantCharacterEventKind.show
              ? const CharacterEventShow()
              : const CharacterEventHide(),
        );
      case AssistantPlaybackMessage():
        _thankForLike(message.playback);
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
    _cast = assistantCharacterNamed(message.characterName);
    final figure = AssistantFigure.of(_cast, createHand: createHand);
    if (figure is HawkinFigure) {
      figure.leeway = _leeway;
      figure.onWalk = _walkBy;
      figure.onInputChanged = _syncHawkinInput;
    }
    _figure = figure;
    _layout = _layOut();
    _skin.addListener(_wearSkin);
    _skin.value = _cast.skinNamed(message.skin);
    _announceEnabled = message.announceEnabled;
    _locale = message.locale.toLocale();
    _applyTheme(message.theme);
    _playback.update(message.playback);
    _character = Character.withStreams(
      _cast.name,
      send: _sendCommand,
      status: _readStatus,
      events: _events.stream,
      frames: _frames.stream,
    );
    _bubble.addListener(_onBubbleChanged);
    _platformEvents = platform.events.listen(_onPlatformEvent);
    _dragEndedSub = platform.dragEnded.listen(_onNativeDragEnded);
    _initialized = true;

    await _refreshDisplays();
    final place = message.place;
    if (place == null) {
      _restAtBottomRight();
    } else {
      _restAt(place);
    }
    _syncInput();
    _mount();
    await platform.showWindow();
    _send(const AssistantReadyMessage());
  }

  void _onFrame(AssistantFrameMessage message) {
    final character = _character;
    if (character == null) return;
    final frame = CharacterFrameSignal(
      character: _cast.name,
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

  /// The character answers a new like of the track that is on.
  void _thankForLike(AssistantPlaybackSnapshot next) {
    final thanks = _figure.thanks;
    final last = _playback.snapshot;
    if (thanks == null || last.trackKey != next.trackKey) return;
    if (last.isLiked == false && next.isLiked == true) {
      _send(AssistantPlayAnimationMessage(animation: thanks));
    }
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
      _skin.value = _cast.skinNamed(message.skin);
      _maskAt = 0;
    }
    if (message.announceEnabled != null) {
      _announceEnabled = message.announceEnabled!;
    }
  }

  void _wearSkin() => _figure.wear(_skin.value);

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
        figure: _figure,
        locale: _locale,
        brightness: _brightness,
        onDrag: _dragBy,
        onDragStart: _onDragStart,
        onDragEnd: _onPanEnd,
        announceEnabled: () => _announceEnabled,
        onAnnounceChanged: (value) {
          _announceEnabled = value;
          _send(AssistantSetAnnounceMessage(enabled: value));
        },
        skins: _cast.skins,
        skin: _skin,
        onSkinChanged: (name) {
          final next = _cast.skinNamed(name);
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
  Future<CharacterCommandResponse> _sendCommand(
    CharacterCommand command,
  ) async {
    if (command is CharacterCommandPlay) {
      _send(AssistantPlayAnimationMessage(animation: command.animation));
      return CharacterCommandResponse(
        character: _cast.name,
        requestId: Uint64.fromBigInt(BigInt.from(++_requestId)),
      );
    }
    return CharacterCommandResponse(character: _cast.name);
  }

  Future<CharacterStatusResponse> _readStatus() async {
    final frame = _lastFrame;
    return CharacterStatusResponse(
      character: _cast.name,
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
        unawaited(
          _refreshDisplays().then((_) {
            if (_nativeDragRunning) {
              // The runner owns the window until `drag_ended`.
              _reclampPending = true;
            } else {
              _reclamp();
            }
          }),
        );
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
    _dragEndedSub?.cancel();
    _bubble.hide();
    if (_origin case final origin?) _send(AssistantPlaceMessage(origin));
    _events.add(const CharacterEventHide());
    await delay(kAssistantPresenceDuration + const Duration(milliseconds: 40));
    try {
      await platform.detach();
    } on Object catch (error) {
      warn$('Could not detach the assistant overlay: $error');
    }
    _figure.dispose();
    exitProcess(0);
  }

  Future<void> _refreshDisplays() async {
    try {
      _displays = AssistantDisplay.fromFlat(
        await platform.displayInfo(),
        space: platform.desktopSpace,
      );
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

  bool get _logical => platform.desktopSpace == AssistantDesktopSpace.logical;

  bool get _nativeDragRunning =>
      _drag == _Drag.native || _drag == _Drag.pendingNative;

  /// The cached monitor containing [point] (a window origin in desktop units),
  /// or the primary when none contains it.
  AssistantDisplay? _displayFor(Offset point) {
    for (final display in _displays) {
      if (display.bounds.contains(point)) return display;
    }
    return _primaryDisplay();
  }

  /// The monitor containing [point] in the shared logical space, else the one
  /// nearest to it, else the primary.
  AssistantDisplay? _displayAt(Offset point) {
    AssistantDisplay? nearest;
    var best = double.infinity;
    for (final display in _displays) {
      if (display.bounds.contains(point)) return display;
      final r = display.bounds;
      final dx =
          (r.left - point.dx).clamp(0.0, double.infinity) +
          (point.dx - r.right).clamp(0.0, double.infinity);
      final dy =
          (r.top - point.dy).clamp(0.0, double.infinity) +
          (point.dy - r.bottom).clamp(0.0, double.infinity);
      final distance = dx * dx + dy * dy;
      if (distance < best) {
        best = distance;
        nearest = display;
      }
    }
    return nearest ?? _primaryDisplay();
  }

  /// The monitor a window at [origin] belongs to: by its character's center in
  /// the logical space, by its origin in the physical one.
  AssistantDisplay? _displayOfWindow(Offset origin) => _logical
      ? _displayAt(origin + _layout.characterBox.center)
      : _displayFor(origin);

  void _restAtBottomRight() {
    final display = _primaryDisplay();
    if (display == null) return;
    final area = display.workArea;
    final scale = display.unitScale;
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

  /// Open where the assistant before this one was. All characters stand on the
  /// same point of the window, so that the next one appears in its place.
  void _restAt(Offset place) {
    final display = _displayOfWindow(place);
    if (display == null) return;
    final scale = display.unitScale;
    final origin = clampRectToArea(
      place & (_layout.size * scale),
      display.workArea,
    ).topLeft;
    _placeWindow(origin, scale);
    _rememberRest(origin, scale);
  }

  /// Refresh the layout and the input region for the bubble. The window itself
  /// never resizes: it is born at the fixed overlay size, so opening a bubble
  /// cannot rescale the sheep or race the compositor's configure.
  void _onBubbleChanged() {
    if (_shuttingDown) return;
    _layout = _layOut();
    _syncInput();
  }

  AssistantWindowLayout _layOut() => assistantWindowLayout(
    characterSize: _figure.boxSize,
    bubbleSize: _bubble.content?.boxSize,
    headInBox: _figure.headInBox,
  );

  /// How far the window can go to the left and to the right inside the work
  /// area, in logical pixels.
  (double, double) _leeway() {
    final start = _origin;
    final display = start == null ? null : _displayOfWindow(start);
    if (start == null || display == null || _drag != _Drag.idle) {
      return (0, 0);
    }
    final scale = display.unitScale;
    final area = display.workArea;
    final right = area.right - start.dx - _layout.size.width * scale;
    return (
      math.max(0, (start.dx - area.left) / scale),
      math.max(0, right / scale),
    );
  }

  /// The character walks by [pixels] logical pixels and the window goes along.
  /// While the user drags the window it walks on the spot.
  void _walkBy(double pixels) {
    final start = _origin;
    if (_shuttingDown || start == null || _drag != _Drag.idle) return;
    final display = _displayOfWindow(start);
    if (display == null) return;
    final scale = display.unitScale;
    final moved = start.translate(pixels * scale, 0);
    final origin = clampRectToArea(
      moved & (_layout.size * scale),
      display.workArea,
    ).topLeft;
    _placeWindow(origin, scale);
    _rememberRest(origin, scale);
  }

  /// Follow a command-driven travel: the runtime's place is measured from where
  /// the character rested, and the whole window — the assistant and its bubble —
  /// clamps to the display work area, the same as the drag path.
  void _onCommandFrame(CharacterFrameSignal frame) {
    if (_shuttingDown) return;
    if (!frame.visible) {
      _hideInput();
      return;
    }
    final entering = !_wasVisible;
    if (entering) {
      _wasVisible = true;
      _showInput();
    }
    final facing = frame.facing > 0 ? 1 : -1;
    final turned = _lastFacing != null && _lastFacing != facing;
    _lastFacing = facing;
    if (turned && frame.blocks.isNotEmpty) {
      // The old silhouette is mirrored wrong until the new one is rasterized.
      _turnFull = true;
      _syncInput();
    }
    _refreshInput(frame, force: entering || turned);
    final place = (frame.left, frame.top);
    if (_drag == _Drag.pendingNative) {
      // The drag may still be refused: keep the place apart from `_lastPlace`
      // so a refusal can apply it instead of mistaking it for a repeat.
      _deferredPlace = place;
      return;
    }
    if (place == _lastPlace) return;
    if (_drag == _Drag.native) {
      // The runner owns the window; remember the place so the drag's end
      // re-anchors the runtime's (0, 0) correctly.
      _lastPlace = place;
      return;
    }
    _applyPlace(place);
  }

  /// Move the window to the command [place], measured from the rest center.
  void _applyPlace((double, double) place) {
    final restCenter = _restCenter;
    final start = _origin;
    if (restCenter == null || start == null) return;
    final display = _displayOfWindow(start);
    if (display == null) return;
    final origin = originForCommandPlace(
      restCenter: restCenter,
      place: Offset(place.$1, place.$2),
      layout: _layout,
      scaleFactor: display.unitScale,
      area: display.workArea,
    );
    _lastPlace = place;
    _placeWindow(origin, display.unitScale);
  }

  /// Anchor the runtime's (0, 0) to where the character now stands, after a
  /// move the runtime did not drive. [origin] is the window's top left in
  /// desktop units. The character stands at rest + place, so the place the
  /// runtime already carries comes off the center.
  void _rememberRest(Offset origin, double scale) {
    final place = _lastPlace;
    _restCenter =
        (origin + _layout.characterBox.center * scale) / scale -
        (place == null ? Offset.zero : Offset(place.$1, place.$2));
  }

  /// The sheep appears: its whole box takes input for one presence envelope,
  /// so the slide-in and the first rasterization are never cut by the mask.
  void _showInput() {
    final generation = ++_presenceGeneration;
    _presenceFull = true;
    _syncInput();
    unawaited(
      delay(kAssistantPresenceDuration).then((_) {
        if (_shuttingDown || generation != _presenceGeneration) return;
        _presenceFull = false;
        _syncInput();
      }),
    );
  }

  /// The sheep leaves: keep its input until the exit envelope has played, then
  /// go fully click-through. A visible frame in between cancels the clearing.
  void _hideInput() {
    if (!_wasVisible) return;
    _wasVisible = false;
    final generation = ++_presenceGeneration;
    unawaited(
      delay(kAssistantPresenceDuration).then((_) {
        if (_shuttingDown || generation != _presenceGeneration) return;
        _maskGeneration++;
        _figureInput = const [];
        _presenceFull = false;
        _turnFull = false;
        _syncInput();
      }),
    );
  }

  /// Tell the compositor which parts of the overlay accept pointer input: the
  /// sheep's own silhouette (click and drag) and, while open, the bubble (pure
  /// interaction). Everything else stays transparent and clicks through.
  void _syncInput() {
    final canvas = _figure.canvasInBox(_layout.characterBox);
    final bubble = _layout.bubbleBox;
    // Until the first silhouette is rasterized the mask would be empty, which
    // makes the whole window click-through: keep the character box instead.
    final awaitingMask = _wasVisible && _figureInput.isEmpty;
    unawaited(
      platform.setInput([
        if (_presenceFull || _turnFull || awaitingMask)
          _layout.characterBox
        else
          for (final run in _figureInput) run.shift(canvas.topLeft),
        if (bubble != null) bubble,
      ]),
    );
  }

  /// Push Hawkin's current input mask immediately so moving frames never get
  /// clipped waiting for the 250 ms polling interval.
  void _syncHawkinInput() {
    if (_shuttingDown || !_wasVisible) return;
    final figure = _figure;
    if (figure is! HawkinFigure) return;
    final canvas = figure.canvasInBox(_layout.characterBox);
    _maskGeneration++;
    _figureInput = figure.currentInputRuns(canvas.size);
    _turnFull = false;
    _syncInput();
  }

  /// Rasterize the sheep's silhouette into input runs, a few times a second:
  /// the pose breathes every tick, but the silhouette barely moves between
  /// quarter seconds, and the compositor need not churn its region every frame.
  void _refreshInput(CharacterFrameSignal frame, {bool force = false}) {
    if (frame.blocks.isEmpty) return;
    final now = DateTime.now().millisecondsSinceEpoch;
    if (!force && now - _maskAt < 250) return;
    _maskAt = now;
    final generation = ++_maskGeneration;
    final canvas = _figure.canvasInBox(_layout.characterBox);
    unawaited(
      _figure
          .inputRuns(frame, canvas)
          .then(
            (runs) {
              if (_shuttingDown || generation != _maskGeneration) return;
              _figureInput = runs;
              _turnFull = false;
              _syncInput();
            },
            onError: (Object error) {
              warn$('Could not rasterize the assistant input mask: $error');
              if (_shuttingDown || generation != _maskGeneration) return;
              _turnFull = false;
              _syncInput();
            },
          ),
    );
  }

  /// Put the window's top left at [origin], in desktop units. The runner takes
  /// logical screen pixels, so the unit scale converts back on the way out.
  void _placeWindow(Offset origin, double scale) {
    _placementRevision++;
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

  /// A pan won the arena. A runner that drags natively takes over the window
  /// from its own press anchor; any other runner (or a failed handshake) falls
  /// back to the pointer deltas of [_dragBy].
  void _onDragStart() {
    if (_shuttingDown) return;
    if (!platform.nativeDrag) {
      _drag = _Drag.legacy;
      return;
    }
    if (_drag != _Drag.idle) return;
    _drag = _Drag.pendingNative;
    _panEnded = false;
    unawaited(_startNativeDrag());
  }

  Future<void> _startNativeDrag() async {
    final dragId = ++_nextDragId;
    _activeDragId = dragId;
    var started = false;
    Object? failure;
    try {
      started = await Future.any<bool>([
        platform.startDrag(dragId),
        delay(
          kAssistantDragStartTimeout,
        ).then<bool>((_) => throw TimeoutException('start_drag got no answer')),
      ]);
    } on Object catch (error) {
      failure = error;
    }
    if (_drag != _Drag.pendingNative || _activeDragId != dragId) return;
    if (started && failure == null) {
      _drag = _Drag.native;
      _pendingDragDelta = Offset.zero;
      _mergeDeferredPlace();
      // The pan may already be over by the time the runner answered.
      if (_panEnded) _armWatchdog();
      return;
    }

    // Refused or unavailable: the window is Dart's again.
    _activeDragId = null;
    final replay = _pendingDragDelta;
    _pendingDragDelta = Offset.zero;
    final deferred = _deferredPlace;
    _deferredPlace = null;
    if (failure != null) {
      warn$('Native assistant drag unavailable, using deltas: $failure');
      // A late `true` must not leave the runner dragging under Dart's deltas.
      if (failure is TimeoutException) unawaited(_cancelQuietly());
    }
    _drag = failure != null ? _Drag.legacy : _Drag.idle;
    if (deferred != null && deferred != _lastPlace) _applyPlace(deferred);
    if (failure != null) {
      if (replay != Offset.zero) _dragBy(replay);
      if (_panEnded) _drag = _Drag.idle;
    }
    if (_reclampPending) {
      _reclampPending = false;
      _reclamp();
    }
  }

  /// Closes the runner's drag session after a timed out `start_drag`. A late
  /// start may already have moved the window, so Dart adopts where the runner
  /// left it, unless Dart moved or started dragging again meanwhile.
  Future<void> _cancelQuietly() async {
    final generation = _dragGeneration;
    final revisionBefore = _placementRevision;
    Rect? rect;
    try {
      rect = await platform.cancelDrag();
    } on Object catch (error) {
      warn$('Could not cancel the assistant drag: $error');
    }
    if (rect == null) return;
    if (_shuttingDown ||
        generation != _dragGeneration ||
        revisionBefore != _placementRevision ||
        _drag == _Drag.native ||
        _drag == _Drag.pendingNative) {
      return;
    }
    // Only a runner in the logical space drags natively, so the rect is
    // already in desktop units.
    _origin = rect.topLeft;
    _rememberRest(rect.topLeft, 1.0);
  }

  void _mergeDeferredPlace() {
    final deferred = _deferredPlace;
    if (deferred == null) return;
    _lastPlace = deferred;
    _deferredPlace = null;
  }

  /// The pan ended or was cancelled. A legacy drag is over; a native one ends
  /// with the runner's `drag_ended`, which should follow the release at once.
  /// Only from here does the watchdog run, so a long drag is never cut short.
  void _onPanEnd() {
    _panEnded = true;
    if (_drag == _Drag.legacy) {
      _drag = _Drag.idle;
    } else if (_drag == _Drag.native) {
      _armWatchdog();
    }
  }

  void _armWatchdog() {
    final generation = ++_dragGeneration;
    unawaited(
      delay(kAssistantDragWatchdog).then((_) async {
        if (_shuttingDown || _drag != _Drag.native) return;
        if (generation != _dragGeneration) return;
        warn$('The assistant drag never ended; resuming command placement.');
        // Close the runner's session too, or it keeps refusing `set_rect`, and
        // adopt where it left the window so the next place does not jump back.
        Rect? rect;
        try {
          rect = await platform.cancelDrag();
        } on Object catch (error) {
          warn$('Could not cancel the assistant drag: $error');
        }
        if (_shuttingDown || _drag != _Drag.native) return;
        if (generation != _dragGeneration) return;
        if (rect != null) {
          _origin = rect.topLeft;
          _rememberRest(rect.topLeft, 1.0);
        }
        _finishNativeDrag();
      }),
    );
  }

  /// The runner reports where the window ended up. It is the only writer of
  /// the position during a drag, so Dart adopts it without a `set_rect`.
  void _onNativeDragEnded(AssistantDragEnd end) {
    if (_shuttingDown) return;
    // An end that answers an older drag (already cancelled or replaced) must
    // not move or release the current one.
    if (end.dragId != null && end.dragId != _activeDragId) return;
    final rect = end.rect;
    // Only a runner in the logical space drags natively, so the rect is
    // already in desktop units.
    _origin = rect.topLeft;
    _rememberRest(rect.topLeft, 1.0);
    _finishNativeDrag();
  }

  void _finishNativeDrag() {
    _drag = _Drag.idle;
    _activeDragId = null;
    _pendingDragDelta = Offset.zero;
    _mergeDeferredPlace();
    _dragGeneration++;
    if (_reclampPending) {
      _reclampPending = false;
      _reclamp();
    }
  }

  /// Move the window by a pointer drag, in logical pixels, clamped so neither
  /// the character nor the bubble leaves the display work area. Only the
  /// delta-driven path: a runner-driven drag never reaches the window from here.
  void _dragBy(Offset delta) {
    if (_shuttingDown) return;
    if (_drag == _Drag.pendingNative) {
      _pendingDragDelta += delta;
      return;
    }
    final legacy =
        _drag == _Drag.legacy || (_drag == _Drag.idle && !platform.nativeDrag);
    if (!legacy) return;
    final start = _origin;
    if (start == null) return;
    final AssistantDisplay? display;
    final double scale;
    final Offset origin;
    if (_logical) {
      scale = 1.0;
      origin = start + delta;
      // Pick the monitor by where the character stood when the move began: the
      // Linux layer-shell runner reads the rect as margins of the current
      // output and cannot carry the window to another one.
      display = _displayAt(start + _layout.characterBox.center);
    } else {
      display = _displayFor(start);
      scale = display?.unitScale ?? 1.0;
      origin = start + delta * scale;
    }
    if (display == null) {
      _placeWindow(origin, scale);
      _rememberRest(origin, scale);
      return;
    }
    final clamped = clampRectToArea(
      origin & (_layout.size * scale),
      display.workArea,
    );
    _placeWindow(clamped.topLeft, scale);
    _rememberRest(clamped.topLeft, scale);
  }

  /// Keep the window inside the work area after a scale change, holding the
  /// character's center.
  void _reclamp() {
    final start = _origin;
    if (start == null) return;
    final display = _displayOfWindow(start);
    if (display == null) return;
    final scale = display.unitScale;
    final origin = originForCharacterTarget(
      target: start + _layout.characterBox.center * scale,
      layout: _layout,
      scaleFactor: scale,
      area: display.workArea,
    );
    _placeWindow(origin, scale);
    _rememberRest(origin, scale);
  }
}
