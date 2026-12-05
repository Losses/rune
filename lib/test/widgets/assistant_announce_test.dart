import 'dart:async';
import 'dart:typed_data';
import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/widgets/assistant/assistant_announce.dart';
import 'package:rune/widgets/assistant/assistant_bubble.dart';

PlaybackStatus _track({
  required String item,
  String? title,
  String? artist,
  double progress = 0,
}) => PlaybackStatus(
  sessionId: 'local',
  state: PlaybackState.playing,
  progressSeconds: progress,
  progressPercentage: 0,
  duration: 10,
  playbackMode: PlaybackMode.sequential,
  ready: true,
  libPath: '/music',
  item: item,
  title: title,
  artist: artist,
);

void main() {
  setUpAll(SettingsManager.useInMemoryForTesting);

  late StreamController<RustSignalPack<PlaybackStatus>> messages;
  late StreamController<CharacterEvent> events;
  late PlaybackStatusProvider status;
  late List<CharacterCommand> sent;
  late Character character;
  late AssistantBubbleController bubble;
  late bool enabled;
  late AssistantAnnouncer announcer;

  setUp(() {
    messages = StreamController<RustSignalPack<PlaybackStatus>>.broadcast(
      sync: true,
    );
    events = StreamController<CharacterEvent>.broadcast();
    status = PlaybackStatusProvider(statusStream: messages.stream);
    sent = [];
    character = Character.withStreams(
      'Bellamy',
      send: (command) async {
        sent.add(command);
        return CharacterCommandResponse(
          character: 'Bellamy',
          requestId: Uint64.fromBigInt(BigInt.from(1)),
        );
      },
      status: () async => throw StateError('unused'),
      events: events.stream,
      frames: const Stream.empty(),
    );
    bubble = AssistantBubbleController();
    enabled = true;
    announcer = AssistantAnnouncer(
      character: character,
      status: status,
      bubble: bubble,
      enabled: () => enabled,
      l10n: () => lookupAppLocalizations(const Locale('en')),
      events: events.stream,
    );
  });

  tearDown(() async {
    announcer.dispose();
    bubble.dispose();
    status.dispose();
    await messages.close();
    await events.close();
  });

  List<String> spoken() => [
    for (final command in sent)
      if (command is CharacterCommandSpeak) command.text,
  ];

  testWidgets('a new track is spoken and shown, then hidden on completion', (
    tester,
  ) async {
    messages.add(
      RustSignalPack(
        _track(item: 'a', title: 'Song', artist: 'Artist'),
        Uint8List(0),
      ),
    );
    await tester.pump();
    expect(bubble.content, isA<AssistantDialogueBubble>());
    expect(
      (bubble.content! as AssistantDialogueBubble).text,
      'Now playing: Song by Artist',
    );
    expect(spoken(), ['Now playing: Song by Artist']);

    events.add(
      CharacterEventRequestComplete(
        id: Uint64.fromBigInt(BigInt.from(1)),
        outcome: CharacterOutcome.completed,
      ),
    );
    await tester.pump();
    expect(bubble.isOpen, isFalse);
  });

  testWidgets('a track without an artist uses the no-artist line', (
    tester,
  ) async {
    messages.add(
      RustSignalPack(_track(item: 'a', title: 'Song'), Uint8List(0)),
    );
    await tester.pump();
    expect(spoken(), ['Now playing: Song']);
  });

  testWidgets('the announce setting gates the announcement', (tester) async {
    enabled = false;
    messages.add(
      RustSignalPack(
        _track(item: 'a', title: 'Song', artist: 'Artist'),
        Uint8List(0),
      ),
    );
    await tester.pump();
    expect(bubble.isOpen, isFalse);
    expect(spoken(), isEmpty);
  });

  testWidgets('a position update on the same track does not re-announce', (
    tester,
  ) async {
    messages.add(
      RustSignalPack(
        _track(item: 'a', title: 'Song', artist: 'Artist'),
        Uint8List(0),
      ),
    );
    await tester.pump();
    expect(spoken(), hasLength(1));

    messages.add(
      RustSignalPack(
        _track(item: 'a', title: 'Song', artist: 'Artist', progress: 5),
        Uint8List(0),
      ),
    );
    await tester.pump();
    expect(spoken(), hasLength(1));
  });
}