import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:fluent_ui/fluent_ui.dart' as fluent;
import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/config/theme.dart';
import 'package:rune/constants/configurations.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/utils/storage_key_manager.dart';
import 'package:rune/widgets/assistant/assistant_ipc.dart';
import 'package:rune/widgets/assistant/assistant_window.dart';

/// Collects the host's stdin writes as protocol lines.
class _LineRecorder implements StreamConsumer<List<int>> {
  final List<String> lines = [];

  @override
  Future<void> addStream(Stream<List<int>> stream) async {
    await for (final chunk in stream) {
      lines.addAll(
        utf8.decode(chunk).split('\n').where((line) => line.isNotEmpty),
      );
    }
  }

  @override
  Future<void> close() async {}
}

class _FakeChild implements AssistantChildProcess {
  final StreamController<List<int>> _stdout = StreamController<List<int>>();
  final StreamController<List<int>> _stderr = StreamController<List<int>>();
  final Completer<int> _exit = Completer<int>();
  final _LineRecorder _recorder = _LineRecorder();
  late final IOSink _stdin = IOSink(_recorder);
  bool killed = false;

  @override
  Stream<List<int>> get stdout => _stdout.stream;

  @override
  Stream<List<int>> get stderr => _stderr.stream;

  @override
  IOSink get stdin => _stdin;

  @override
  Future<int> get exitCode => _exit.future;

  @override
  bool kill() {
    killed = true;
    exitWith(-9);
    return true;
  }

  void emit(AssistantChildMessage message) {
    _stdout.add(utf8.encode('${encodeAssistantIpcLine(message.toJson())}\n'));
  }

  void exitWith(int code) {
    if (!_exit.isCompleted) _exit.complete(code);
  }

  List<AssistantHostMessage> get messages => [
    for (final line in _recorder.lines)
      if (decodeAssistantIpcLine(line) case final json?)
        if (AssistantHostMessage.fromJson(json) case final message?) message,
  ];
}

PlaybackStatus _track({
  required String item,
  String? title,
  String? coverArtPath,
  PlaybackState state = PlaybackState.playing,
}) => PlaybackStatus(
  sessionId: 'local',
  state: state,
  progressSeconds: 0,
  progressPercentage: 0,
  duration: 10,
  playbackMode: PlaybackMode.sequential,
  ready: true,
  buffering: false,
  libPath: '/music',
  item: item,
  title: title,
  coverArtPath: coverArtPath,
);

void main() {
  setUpAll(SettingsManager.useInMemoryForTesting);

  late _FakeChild child;
  late StreamController<RustSignalPack<PlaybackStatus>> signals;
  late PlaybackStatusProvider status;
  late StreamController<CharacterFrameSignal> frames;
  late StreamController<CharacterEvent> events;
  late List<CharacterCommand> sent;
  late Character character;
  late List<String> unloaded;
  late List<String> actions;
  late List<bool> likedWrites;
  AssistantProcessHost? host;

  setUp(() async {
    StorageKeyManager.initialize(null);
    await SettingsManager().removeValue(kAssistantAnnounceTrackKey);
    await SettingsManager().removeValue(kAssistantSheepSkinKey);
    // The test platform reads no native accent; pin one like the child does.
    appTheme.color = fluent.Colors.blue;

    child = _FakeChild();
    signals = StreamController<RustSignalPack<PlaybackStatus>>.broadcast(
      sync: true,
    );
    status = PlaybackStatusProvider(statusStream: signals.stream);
    frames = StreamController<CharacterFrameSignal>.broadcast();
    events = StreamController<CharacterEvent>.broadcast();
    sent = [];
    character = Character.withStreams(
      'Bellamy',
      send: (command) async {
        sent.add(command);
        return CharacterCommandResponse(
          character: 'Bellamy',
          requestId: Uint64.fromBigInt(BigInt.from(sent.length)),
        );
      },
      status: () async => throw StateError('unused'),
      events: events.stream,
      frames: frames.stream,
    );
    unloaded = [];
    actions = [];
    likedWrites = [];
    host = null;
  });

  tearDown(() async {
    child.exitWith(0);
    await host?.dispose();
    status.dispose();
    await signals.close();
    await frames.close();
    await events.close();
  });

  Future<AssistantProcessHost?> openHost({
    Offset? place,
    Duration exitTimeout = const Duration(milliseconds: 1500),
    Future<AssistantChildProcess> Function()? spawn,
  }) => AssistantProcessHost.open(
    status: status,
    place: place,
    spawn: spawn ?? () async => child,
    loadCharacter: (_) async => character,
    unloadCharacter: (name) async => unloaded.add(name),
    createGroove: (_) => null,
    resolveCoverArt: (_) async => '/local/cover.jpg',
    fetchLiked: (_) async => true,
    writeLiked: (item, liked) async {
      likedWrites.add(liked);
      return liked;
    },
    onPlayPause: () => actions.add('play_pause'),
    onPrevious: () => actions.add('previous'),
    onNext: () => actions.add('next'),
    onMode: (mode) => actions.add('mode:${mode.name}'),
    exitTimeout: exitTimeout,
  );

  // The host awaits settings futures created outside the fake async zone, so
  // every body runs inside [WidgetTester.runAsync]. This yield lets the real
  // event loop deliver IPC lines and stream events, then a frame fires the
  // playback provider's frame-scheduled notification.
  Future<void> settle(WidgetTester tester) async {
    await Future<void>.delayed(Duration.zero);
    await tester.pump();
  }

  CharacterFrameSignal frame({double left = 0, double top = 0}) =>
      CharacterFrameSignal(
        character: 'Bellamy',
        x: 0,
        y: 0,
        hx: 0,
        hy: 0,
        flags: 0,
        ears: const [],
        spin: 0,
        left: left,
        top: top,
        facing: -1,
        state: CharacterState.idle,
        visible: true,
        idleOn: true,
        blocks: const [1, 2],
        jumps: const [],
      );

  testWidgets('open sends init, then streams frames only after ready', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      expect(host, isNotNull);

      final inits = child.messages.whereType<AssistantInitMessage>().toList();
      expect(inits, hasLength(1));
      expect(inits.single.characterName, 'Bellamy');
      expect(inits.single.skin, 'Classic');
      expect(inits.single.announceEnabled, isFalse);
      expect(inits.single.playback.state, PlaybackState.stopped);

      // Before ready, poses are not forwarded.
      frames.add(frame(left: 5));
      await settle(tester);
      expect(child.messages.whereType<AssistantFrameMessage>(), isEmpty);

      child.emit(const AssistantReadyMessage());
      await settle(tester);
      expect(host!.isOpen, isTrue);
      expect(sent.whereType<CharacterCommandShow>(), hasLength(1));
      expect(child.messages.whereType<AssistantPlaybackMessage>(), isNotEmpty);
      expect(child.messages.whereType<AssistantThemeMessage>(), isNotEmpty);

      frames.add(frame(left: 12, top: 34));
      await settle(tester);
      final forwarded = child.messages.whereType<AssistantFrameMessage>().last;
      expect(forwarded.left, 12);
      expect(forwarded.top, 34);
      expect(forwarded.blocks, [1, 2]);

      events.add(const CharacterEventShow());
      events.add(const CharacterEventHide());
      await settle(tester);
      expect(
        child.messages.whereType<AssistantCharacterEventMessage>().map(
          (message) => message.kind,
        ),
        [AssistantCharacterEventKind.show, AssistantCharacterEventKind.hide],
      );
    });
  });

  testWidgets('child commands drive the real APIs and settings', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      child.emit(const AssistantPlayAnimationMessage(animation: 'Bounce'));
      await settle(tester);
      expect(
        sent.whereType<CharacterCommandPlay>().map(
          (command) => command.animation,
        ),
        ['Bounce'],
      );

      child.emit(const AssistantSetAnnounceMessage(enabled: true));
      await settle(tester);
      expect(host!.announceEnabled, isTrue);
      expect(
        await SettingsManager().getValue<bool>(kAssistantAnnounceTrackKey),
        isTrue,
      );

      child.emit(const AssistantSetSkinMessage(skin: 'Punk'));
      await settle(tester);
      expect(
        sent.whereType<CharacterCommandSetSkin>().map(
          (command) => command.skin,
        ),
        contains('Punk'),
      );
      expect(
        await SettingsManager().getValue<String>(kAssistantSheepSkinKey),
        'Punk',
      );
      expect(
        child.messages.whereType<AssistantSettingsMessage>().last.skin,
        'Punk',
      );

      child.emit(
        const AssistantPlaybackActionMessage(
          action: AssistantPlaybackAction.previous,
        ),
      );
      child.emit(
        const AssistantPlaybackActionMessage(
          action: AssistantPlaybackAction.next,
        ),
      );
      child.emit(
        const AssistantPlaybackActionMessage(
          action: AssistantPlaybackAction.mode,
          mode: PlaybackMode.shuffle,
        ),
      );
      await settle(tester);
      expect(actions, ['previous', 'next', 'mode:shuffle']);

      // While playing, play/pause pauses through the injected callback.
      signals.add(RustSignalPack(_track(item: 'a'), Uint8List(0)));
      await settle(tester);
      child.emit(
        const AssistantPlaybackActionMessage(
          action: AssistantPlaybackAction.playPause,
        ),
      );
      await settle(tester);
      expect(actions.last, 'play_pause');
    });
  });

  testWidgets('a settings change in the main window forwards to the child', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      await SettingsManager().setValue(kAssistantSheepSkinKey, 'Punk');
      await settle(tester);
      expect(
        child.messages.whereType<AssistantSettingsMessage>().last.skin,
        'Punk',
      );

      await SettingsManager().setValue(kAssistantAnnounceTrackKey, true);
      await settle(tester);
      expect(host!.announceEnabled, isTrue);
      expect(
        child.messages
            .whereType<AssistantSettingsMessage>()
            .last
            .announceEnabled,
        isTrue,
      );
    });
  });

  testWidgets('playback forwards with the cover and like resolved here', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      signals.add(
        RustSignalPack(
          _track(item: 'a', title: 'Song', coverArtPath: '/covers/a.jpg'),
          Uint8List(0),
        ),
      );
      await settle(tester);
      // The snapshot cooldown is a real timer inside runAsync.
      await Future<void>.delayed(const Duration(milliseconds: 120));
      await tester.pump();

      final snapshot = child.messages
          .whereType<AssistantPlaybackMessage>()
          .last
          .playback;
      expect(snapshot.title, 'Song');
      expect(snapshot.coverArtLocalPath, '/local/cover.jpg');
      expect(snapshot.isLiked, isTrue);
      expect(snapshot.trackKey, isNotNull);

      child.emit(const AssistantToggleLikedMessage(liked: false));
      await settle(tester);
      expect(likedWrites, [false]);
      await Future<void>.delayed(const Duration(milliseconds: 120));
      await tester.pump();
      expect(
        child.messages
            .whereType<AssistantPlaybackMessage>()
            .last
            .playback
            .isLiked,
        isFalse,
      );
    });
  });

  testWidgets('dispose plays the exit envelope and unloads the character', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      final done = host!.dispose();
      await Future<void>.delayed(Duration.zero);
      final tail = child.messages.skip(child.messages.length - 2).toList();
      expect(tail[0], isA<AssistantCharacterEventMessage>());
      expect(
        (tail[0] as AssistantCharacterEventMessage).kind,
        AssistantCharacterEventKind.hide,
      );
      expect(tail[1], isA<AssistantShutdownMessage>());
      expect(sent.whereType<CharacterCommandHide>(), isNotEmpty);

      child.exitWith(0);
      await done;
      expect(child.killed, isFalse);
      expect(unloaded, ['Bellamy']);
      expect(host!.isOpen, isFalse);
    });
  });

  testWidgets('the host learns where the window was from its last words', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost(place: const Offset(40, 50));
      final init = child.messages.whereType<AssistantInitMessage>().single;
      expect(init.place, const Offset(40, 50));
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      final done = host!.dispose();
      await Future<void>.delayed(Duration.zero);
      // One that never moved is still where it opened.
      expect(host!.place, const Offset(40, 50));
      child.emit(const AssistantPlaceMessage(Offset(700, 80)));
      await Future<void>.delayed(Duration.zero);
      child.exitWith(0);
      await done;
      expect(host!.place, const Offset(700, 80));
    });
  });

  testWidgets('a child that ignores shutdown is killed after the timeout', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost(exitTimeout: const Duration(milliseconds: 100));
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      await host!.dispose();
      expect(child.killed, isTrue);
      expect(unloaded, ['Bellamy']);
    });
  });

  testWidgets('an unexpected child exit cleans the host up', (tester) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      child.exitWith(1);
      await settle(tester);
      expect(host!.isOpen, isFalse);
      expect(unloaded, ['Bellamy']);
      expect(child.killed, isFalse);
    });
  });

  testWidgets('the child asking to close disposes the host', (tester) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      child.exitWith(0);
      child.emit(const AssistantClosedMessage());
      await settle(tester);
      expect(host!.isOpen, isFalse);
      expect(unloaded, ['Bellamy']);
    });
  });

  testWidgets('a second dispose waits until the first one is through', (
    tester,
  ) async {
    await tester.runAsync(() async {
      host = await openHost();
      child.emit(const AssistantReadyMessage());
      await settle(tester);

      unawaited(host!.dispose());
      final second = host!.dispose().then((_) => unloaded.length);
      child.exitWith(0);
      expect(await second, 1);
    });
  });

  testWidgets('a spawn failure is logged and leaves the app running', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final failed = await openHost(
        spawn: () async => throw StateError('no child'),
      );
      expect(failed, isNull);
      expect(unloaded, ['Bellamy']);
    });
  });
}
