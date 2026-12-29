import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart' show ThemeMode;
import 'package:flutter/widgets.dart' hide Characters;

import '../../bindings/bindings.dart'
    show
        CharacterEvent,
        CharacterEventHide,
        CharacterEventShow,
        CharacterFrameSignal,
        PlaybackMode,
        PlaybackState;
import '../../config/theme.dart';
import '../../constants/configurations.dart';
import '../../constants/settings_manager.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/api/get_liked.dart';
import '../../utils/api/play_mode.dart';
import '../../utils/api/play_next.dart';
import '../../utils/api/play_pause.dart';
import '../../utils/api/play_play.dart';
import '../../utils/api/play_previous.dart';
import '../../utils/api/set_liked.dart';
import '../../utils/character.dart';
import '../../utils/locale.dart';
import '../../utils/playing_item.dart';
import '../../utils/process_cover_art_path.dart';
import '../../utils/rune_log.dart';
import 'assistant_announce.dart';
import 'assistant_cast.dart';
import 'assistant_bubble.dart';
import 'assistant_groove.dart';
import 'assistant_ipc.dart';

/// The desktop assistant the app opened, if any: the main-process side of the
/// isolated assistant window.
AssistantProcessHost? $assistantWindow;

/// Open the desktop assistant on a desktop that can show it. Does nothing on
/// the kiosk's headless Linux or off desktop. [status] is the main window's
/// playback provider, whose snapshots the assistant mirrors. It opens at [place],
/// or in the corner of the screen without one.
Future<void> openAssistantWindow({
  required PlaybackStatusProvider status,
  String characterName = 'Bellamy',
  Offset? place,
}) async {
  if ($assistantWindow != null) return;
  $assistantWindow = await AssistantProcessHost.open(
    status: status,
    characterName: characterName,
    place: place,
  );
}

/// The child process as the host sees it: protocol lines out, log noise on
/// stderr, commands in, and an exit to wait for.
abstract class AssistantChildProcess {
  Stream<List<int>> get stdout;
  Stream<List<int>> get stderr;
  IOSink get stdin;
  Future<int> get exitCode;
  bool kill();
}

/// The [AssistantChildProcess] backed by a real OS process.
class _OsChildProcess implements AssistantChildProcess {
  final Process _process;

  _OsChildProcess(this._process);

  @override
  Stream<List<int>> get stdout => _process.stdout;

  @override
  Stream<List<int>> get stderr => _process.stderr;

  @override
  IOSink get stdin => _process.stdin;

  @override
  Future<int> get exitCode => _process.exitCode;

  @override
  bool kill() => _process.kill();
}

/// The main-process side of the isolated desktop assistant.
///
/// The assistant renders in its own `--assistant-window` child process, so a
/// crash or a compositor stall in the overlay can never take the music down,
/// and the child never touches the Rust hub. This host owns everything native
/// to the main process — the character runtime, the groove, the announcer, the
/// settings and the playback state — and forwards it over NDJSON on the
/// child's stdin: pose frames, presence events, playback snapshots (with the
/// cover already resolved to a local file and the like already read), dialogue
/// lines, settings, theme and locale. The child answers on stdout with the
/// user's actions: transport presses, the heart, animation requests and the
/// options bubble's writes, which this host applies through the real APIs.
class AssistantProcessHost with WidgetsBindingObserver {
  final PlaybackStatusProvider status;

  final Future<AssistantChildProcess> Function() spawn;
  final Future<Character> Function(String name) loadCharacter;
  final Future<void> Function(String name) unloadCharacter;
  final AssistantGroove? Function(Character character)? createGroove;
  final Future<String> Function(String path) resolveCoverArt;
  final Future<bool> Function(PlayingItem item) fetchLiked;
  final Future<bool> Function(PlayingItem item, bool liked) writeLiked;
  final VoidCallback onPlayPause;
  final VoidCallback onPrevious;
  final VoidCallback onNext;
  final void Function(PlaybackMode mode) onMode;

  /// How long dispose waits for the child's graceful exit before killing it.
  final Duration exitTimeout;

  /// Where the window opens and, once it has left, where it was: its top left in
  /// desktop units. Null is the corner of the screen.
  Offset? get place => _place;
  Offset? _place;

  AssistantProcessHost({
    required this.status,
    Offset? place,
    Future<AssistantChildProcess> Function()? spawn,
    Future<Character> Function(String name)? loadCharacter,
    Future<void> Function(String name)? unloadCharacter,
    this.createGroove,
    Future<String> Function(String path)? resolveCoverArt,
    Future<bool> Function(PlayingItem item)? fetchLiked,
    Future<bool> Function(PlayingItem item, bool liked)? writeLiked,
    VoidCallback? onPlayPause,
    VoidCallback? onPrevious,
    VoidCallback? onNext,
    void Function(PlaybackMode mode)? onMode,
    this.exitTimeout = const Duration(milliseconds: 1500),
  }) : _place = place,
       spawn =
           spawn ??
           (() async => _OsChildProcess(
             await Process.start(Platform.resolvedExecutable, [
               '--assistant-window',
             ]),
           )),
       loadCharacter = loadCharacter ?? Characters().load,
       unloadCharacter = unloadCharacter ?? Characters().unload,
       resolveCoverArt = resolveCoverArt ?? processCoverArtPath,
       fetchLiked = fetchLiked ?? getLiked,
       writeLiked = writeLiked ?? setLiked,
       onPlayPause = onPlayPause ?? playPause,
       onPrevious = onPrevious ?? playPrevious,
       onNext = onNext ?? playNext,
       onMode = onMode ?? playMode;

  Character? _character;
  AssistantCharacter _cast = kBellamyCharacter;
  AssistantChildProcess? _child;
  bool _childExited = false;
  bool _disposed = false;
  final Completer<void> _ready = Completer<void>();

  AssistantGroove? _groove;
  AssistantAnnouncer? _announcer;
  final AssistantBubbleController _dialogueBubble = AssistantBubbleController();
  StreamSubscription? _announceSetting;
  StreamSubscription? _skinSetting;
  StreamSubscription<CharacterFrameSignal>? _characterFrames;
  StreamSubscription<CharacterEvent>? _characterEvents;
  StreamSubscription? _childStdout;
  StreamSubscription? _childStderr;
  bool _announceEnabled = false;

  /// The playing track's identity and the extras resolved for it: the cover as
  /// a local file and the like state, both read here so the child never calls
  /// the hub.
  String? _trackKey;
  String? _coverLocal;
  bool? _liked;
  int _trackGeneration = 0;
  bool _playbackDirty = false;
  Timer? _playbackTimer;

  late final Future<void> _closing = _close();

  /// Bring up the assistant child and load [characterName] into the runtime.
  ///
  /// Returns the host, or null when the child could not start. A failure here
  /// is logged and leaves the app running.
  static Future<AssistantProcessHost?> open({
    required PlaybackStatusProvider status,
    String characterName = 'Bellamy',
    Offset? place,
    Future<AssistantChildProcess> Function()? spawn,
    Future<Character> Function(String name)? loadCharacter,
    Future<void> Function(String name)? unloadCharacter,
    AssistantGroove? Function(Character character)? createGroove,
    Future<String> Function(String path)? resolveCoverArt,
    Future<bool> Function(PlayingItem item)? fetchLiked,
    Future<bool> Function(PlayingItem item, bool liked)? writeLiked,
    VoidCallback? onPlayPause,
    VoidCallback? onPrevious,
    VoidCallback? onNext,
    void Function(PlaybackMode mode)? onMode,
    Duration exitTimeout = const Duration(milliseconds: 1500),
  }) async {
    final host = AssistantProcessHost(
      status: status,
      place: place,
      spawn: spawn,
      loadCharacter: loadCharacter,
      unloadCharacter: unloadCharacter,
      createGroove: createGroove,
      resolveCoverArt: resolveCoverArt,
      fetchLiked: fetchLiked,
      writeLiked: writeLiked,
      onPlayPause: onPlayPause,
      onPrevious: onPrevious,
      onNext: onNext,
      onMode: onMode,
      exitTimeout: exitTimeout,
    );
    try {
      await host._open(characterName);
      return host;
    } on Object catch (error) {
      warn$('Could not open the desktop assistant window: $error');
      await host.dispose();
      return null;
    }
  }

  /// The character the assistant draws, once loaded.
  Character? get character => _character;

  /// The name of the character this host was opened for.
  String get characterName => _cast.name;

  /// Whether the assistant announces track changes right now.
  bool get announceEnabled => _announceEnabled;

  /// Whether it closes or has closed.
  bool get isClosing => _disposed;

  /// Whether the child booted and the assistant is up.
  bool get isOpen => _ready.isCompleted && !_disposed;

  Future<void> _open(String characterName) async {
    _cast = assistantCharacterNamed(characterName);
    final character = await loadCharacter(characterName);
    _character = character;

    _announceEnabled =
        await $settingsManager.getValue<bool>(kAssistantAnnounceTrackKey) ??
        false;
    _announceSetting = $settingsManager.listenValue<bool>(
      kAssistantAnnounceTrackKey,
      (value) {
        _announceEnabled = value ?? false;
        _send(AssistantSettingsMessage(announceEnabled: _announceEnabled));
      },
    );

    final skin = _cast.skinNamed(
      await $settingsManager.getValue<String>(_cast.skinKey),
    );
    await character.setSkin(skin.name);
    _skinSetting = $settingsManager.listenValue<String>(_cast.skinKey, (value) {
      final next = _cast.skinNamed(value);
      unawaited(_character?.setSkin(next.name));
      _send(AssistantSettingsMessage(skin: next.name));
    });

    final child = await spawn();
    _child = child;
    _childStdout = child.stdout
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen(_onChildLine);
    _childStderr = child.stderr
        .transform(utf8.decoder)
        .transform(const LineSplitter())
        .listen((line) => debug$('assistant: $line'));
    unawaited(
      child.exitCode.then((code) {
        _childExited = true;
        if (_disposed) return;
        debug$('The assistant process exited unexpectedly (code $code)');
        unawaited(dispose());
      }),
    );

    final createGroove = this.createGroove;
    _groove = createGroove != null
        ? createGroove(character)
        : AssistantGroove(
            character: character,
            // The hand hears the music itself and picks its own moves.
            onMusic: _cast.dancesByItself ? _sendMusic : null,
          );
    _announcer = AssistantAnnouncer(
      character: character,
      status: status,
      bubble: _dialogueBubble,
      enabled: () => _announceEnabled,
      l10n: () => lookupAppLocalizations(_assistantLocale()),
    );
    _dialogueBubble.addListener(_onDialogueChanged);
    status.addListener(_onStatus);
    status.progressNotifier.addListener(_onProgress);
    appTheme.addListener(_onTheme);
    WidgetsBinding.instance.addObserver(this);

    _send(
      AssistantInitMessage(
        characterName: characterName,
        skin: skin.name,
        announceEnabled: _announceEnabled,
        locale: AssistantIpcLocale.fromLocale(_assistantLocale()),
        theme: _currentTheme(),
        playback: _currentSnapshot(),
        place: _place,
      ),
    );
  }

  void _sendMusic(List<double> signal) {
    if (!_ready.isCompleted) return;
    _send(
      AssistantMusicMessage(
        signal: Float32List.fromList(signal),
        heardAt: DateTime.now().microsecondsSinceEpoch,
      ),
    );
  }

  void _onChildLine(String line) {
    final json = decodeAssistantIpcLine(line, requirePrefix: true);
    if (json == null) return;
    final message = AssistantChildMessage.fromJson(json);
    if (message == null) return;
    if (message is AssistantPlaceMessage) _place = message.place;
    // Nothing else counts from one that leaves.
    if (_disposed) return;
    switch (message) {
      case AssistantReadyMessage():
        if (!_ready.isCompleted) _ready.complete();
        unawaited(_onReady());
      case AssistantPlayAnimationMessage():
        unawaited(_play(message.animation));
      case AssistantSetAnnounceMessage():
        _setAnnounce(message.enabled);
      case AssistantSetSkinMessage():
        _setSkin(message.skin);
      case AssistantPlaybackActionMessage():
        _onPlaybackAction(message);
      case AssistantToggleLikedMessage():
        unawaited(_toggleLiked(message.liked));
      case AssistantPlaceMessage():
        break;
      case AssistantClosedMessage():
        unawaited(dispose());
    }
  }

  /// The child is up: stream the runtime's poses and presence to it, refresh
  /// the playback extras and show the character.
  Future<void> _onReady() async {
    final character = _character;
    if (_disposed || character == null) return;
    _characterFrames = character.frames.listen((frame) {
      _send(
        AssistantFrameMessage(
          visible: frame.visible,
          facing: frame.facing,
          left: frame.left,
          top: frame.top,
          blocks: Float32List.fromList(frame.blocks),
          jumps: Float32List.fromList(frame.jumps),
        ),
      );
    });
    _characterEvents = character.events.listen((event) {
      if (event is CharacterEventShow) {
        _send(
          const AssistantCharacterEventMessage(
            kind: AssistantCharacterEventKind.show,
          ),
        );
      } else if (event is CharacterEventHide) {
        _send(
          const AssistantCharacterEventMessage(
            kind: AssistantCharacterEventKind.hide,
          ),
        );
      }
    });
    _onStatus();
    _onTheme();
    await character.show();
  }

  Future<void> _play(String animation) async {
    try {
      await _character?.play(animation);
    } on Object catch (error) {
      warn$('Could not queue the assistant animation $animation: $error');
    }
  }

  void _onPlaybackAction(AssistantPlaybackActionMessage message) {
    switch (message.action) {
      case AssistantPlaybackAction.playPause:
        if (status.playbackStatus.state == PlaybackState.playing) {
          onPlayPause();
        } else {
          playPlay();
        }
      case AssistantPlaybackAction.previous:
        onPrevious();
      case AssistantPlaybackAction.next:
        onNext();
      case AssistantPlaybackAction.mode:
        final mode = message.mode;
        if (mode != null) onMode(mode);
    }
  }

  Future<void> _toggleLiked(bool liked) async {
    final item = status.playingItem;
    if (item == null || item.independentFile != null) return;
    final generation = _trackGeneration;
    try {
      final result = await writeLiked(item, liked);
      if (_disposed || generation != _trackGeneration) return;
      _liked = result;
      _playbackDirty = true;
      _flushPlayback();
    } on Object catch (error) {
      warn$('Could not set the like of the assistant track: $error');
    }
  }

  void _setAnnounce(bool value) {
    _announceEnabled = value;
    unawaited($settingsManager.setValue(kAssistantAnnounceTrackKey, value));
  }

  void _setSkin(String name) {
    final next = _cast.skinNamed(name);
    unawaited(_character?.setSkin(next.name));
    _send(AssistantSettingsMessage(skin: next.name));
    unawaited($settingsManager.setValue(_cast.skinKey, next.name));
  }

  void _onProgress() {
    if (_disposed) return;
    _playbackDirty = true;
    _flushPlayback();
  }

  void _onStatus() {
    if (_disposed) return;
    final playback = status.playbackStatus;
    final trackKey = status.playingItem?.toString() ?? playback.item;
    if (trackKey != _trackKey) {
      _trackKey = trackKey;
      _coverLocal = null;
      _liked = null;
      unawaited(_resolveTrackExtras(++_trackGeneration));
    }
    _playbackDirty = true;
    _flushPlayback();
  }

  /// Read the cover and the like for the current track, off the child's path.
  Future<void> _resolveTrackExtras(int generation) async {
    final playback = status.playbackStatus;
    final cover = playback.coverArtPath;
    final item = status.playingItem;
    String? coverLocal;
    bool? liked;
    if (cover != null && cover.isNotEmpty) {
      try {
        coverLocal = await resolveCoverArt(cover);
      } on Object catch (error) {
        warn$('Could not load the assistant cover art: $error');
      }
    }
    if (item != null && item.independentFile == null) {
      try {
        liked = await fetchLiked(item);
      } on Object catch (error) {
        warn$('Could not read the like of the assistant track: $error');
      }
    }
    if (_disposed || generation != _trackGeneration) return;
    _coverLocal = coverLocal;
    _liked = liked;
    _playbackDirty = true;
    _flushPlayback();
  }

  /// Forward playback snapshots at most ten times a second; a track change or
  /// a resolved extra flushes as soon as the cooldown ends.
  void _flushPlayback() {
    if (_disposed || !_ready.isCompleted || !_playbackDirty) return;
    if (_playbackTimer != null) return;
    _playbackDirty = false;
    _send(AssistantPlaybackMessage(playback: _currentSnapshot()));
    _playbackTimer = Timer(const Duration(milliseconds: 100), () {
      _playbackTimer = null;
      _flushPlayback();
    });
  }

  AssistantPlaybackSnapshot _currentSnapshot() {
    final playback = status.playbackStatus;
    return AssistantPlaybackSnapshot(
      title: playback.title,
      artist: playback.artist,
      coverArtLocalPath: _coverLocal,
      progressPercentage: playback.progressPercentage,
      progressSeconds: playback.progressSeconds,
      state: playback.state,
      playbackMode: playback.playbackMode,
      trackKey: _trackKey,
      isLiked: _liked,
    );
  }

  void _onDialogueChanged() {
    final content = _dialogueBubble.content;
    _send(
      AssistantBubbleDialogueMessage(
        text: content is AssistantDialogueBubble ? content.text : '',
      ),
    );
  }

  void _onTheme() {
    _send(
      AssistantThemeMessage(
        theme: _currentTheme(),
        locale: AssistantIpcLocale.fromLocale(_assistantLocale()),
      ),
    );
  }

  AssistantIpcTheme _currentTheme() {
    final mode = appTheme.mode;
    final brightness = switch (mode) {
      ThemeMode.dark => Brightness.dark,
      ThemeMode.light => Brightness.light,
      ThemeMode.system =>
        WidgetsBinding.instance.platformDispatcher.platformBrightness,
    };
    return AssistantIpcTheme(
      brightness: brightness,
      accentColor: appTheme.color.normal.toARGB32(),
    );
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

  @override
  void didChangePlatformBrightness() => _onTheme();

  @override
  void didChangeLocales(List<Locale>? locales) => _onTheme();

  void _send(AssistantHostMessage message) {
    final child = _child;
    if (child == null || _childExited) return;
    try {
      child.stdin.writeln(encodeAssistantIpcLine(message.toJson()));
    } on Object catch (error) {
      warn$('Could not write to the assistant process: $error');
    }
  }

  /// Close the assistant and unload the character. Safe to call more than
  /// once. The child plays its exit envelope and leaves cleanly; a child that
  /// does not exit within [exitTimeout] is killed.
  ///
  /// Everyone who asks waits until all of it is done: the next assistant must
  /// not come while this one still unloads.
  Future<void> dispose() => _closing;

  Future<void> _close() async {
    _disposed = true;

    _playbackTimer?.cancel();
    _announceSetting?.cancel();
    _skinSetting?.cancel();
    _characterFrames?.cancel();
    _characterEvents?.cancel();
    _childStderr?.cancel();
    status.removeListener(_onStatus);
    status.progressNotifier.removeListener(_onProgress);
    appTheme.removeListener(_onTheme);
    WidgetsBinding.instance.removeObserver(this);
    _groove?.dispose();
    _announcer?.dispose();
    _dialogueBubble.removeListener(_onDialogueChanged);
    _dialogueBubble.dispose();

    final character = _character;
    _character = null;
    final child = _child;
    _child = null;
    try {
      await character?.hide();
    } on Object catch (error) {
      warn$('Could not hide the desktop assistant: $error');
    }
    if (child != null && !_childExited) {
      _sendTo(
        child,
        const AssistantCharacterEventMessage(
          kind: AssistantCharacterEventKind.hide,
        ),
      );
      _sendTo(child, const AssistantShutdownMessage());
      try {
        await child.exitCode.timeout(exitTimeout);
      } on TimeoutException {
        child.kill();
      }
    }
    unawaited(_childStdout?.cancel());
    try {
      await unloadCharacter(_cast.name);
    } on Object catch (error) {
      warn$('Could not unload the desktop assistant: $error');
    }
    if ($assistantWindow == this) $assistantWindow = null;
  }

  void _sendTo(AssistantChildProcess child, AssistantHostMessage message) {
    try {
      child.stdin.writeln(encodeAssistantIpcLine(message.toJson()));
    } on Object catch (error) {
      warn$('Could not write to the assistant process: $error');
    }
  }
}
