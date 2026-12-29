import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/status.dart';
import 'package:rune/utils/character.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/utils/storage_key_manager.dart';
import 'package:rune/widgets/assistant/assistant_ipc.dart';
import 'package:rune/widgets/assistant/assistant_switch.dart';
import 'package:rune/widgets/assistant/assistant_window.dart';

/// Leaves as soon as it is told to shut down, and says where it was.
class _ObedientChild
    implements AssistantChildProcess, StreamConsumer<List<int>> {
  final Completer<int> _exit = Completer<int>();
  final StreamController<List<int>> _stdout = StreamController();
  Offset? place;

  @override
  late final IOSink stdin = IOSink(this);

  @override
  Stream<List<int>> get stdout => _stdout.stream;

  @override
  Stream<List<int>> get stderr => const Stream.empty();

  @override
  Future<int> get exitCode => _exit.future;

  @override
  bool kill() => true;

  void leave() {
    if (!_exit.isCompleted) _exit.complete(0);
  }

  @override
  Future<void> addStream(Stream<List<int>> stream) async {
    await for (final chunk in stream) {
      for (final line in utf8.decode(chunk).split('\n')) {
        final json = decodeAssistantIpcLine(line);
        if (json == null) continue;
        switch (AssistantHostMessage.fromJson(json)) {
          case AssistantInitMessage(:final place):
            this.place = place;
          case AssistantShutdownMessage():
            if (place case final place?) {
              final message = AssistantPlaceMessage(place).toJson();
              _stdout.add(utf8.encode('${encodeAssistantIpcLine(message)}\n'));
              await Future<void>.delayed(Duration.zero);
            }
            leave();
          default:
        }
      }
    }
  }

  @override
  Future<void> close() async {}
}

void main() {
  setUpAll(SettingsManager.useInMemoryForTesting);

  late StreamController<RustSignalPack<PlaybackStatus>> signals;
  late PlaybackStatusProvider status;
  late List<String> log;
  late List<_ObedientChild> children;
  String? wanted;
  Object? failure;
  var openTakes = Duration.zero;

  setUp(() {
    StorageKeyManager.initialize(null);
    signals = StreamController<RustSignalPack<PlaybackStatus>>.broadcast();
    status = PlaybackStatusProvider(statusStream: signals.stream);
    log = [];
    children = [];
    wanted = null;
    failure = null;
    openTakes = Duration.zero;
  });

  tearDown(() async {
    status.dispose();
    await signals.close();
  });

  Future<void> open(String name, Offset? place) async {
    if ($assistantWindow != null) return;
    if (failure case final failure?) throw failure;
    final host = await AssistantProcessHost.open(
      status: status,
      characterName: name,
      place: place,
      spawn: () async {
        final child = _ObedientChild();
        children.add(child);
        return child;
      },
      loadCharacter: (name) async {
        log.add('load $name');
        return Character.withStreams(
          name,
          send: (_) async =>
              CharacterCommandResponse(character: name, requestId: null),
          status: () async => throw StateError('unused'),
          events: const Stream.empty(),
          frames: const Stream.empty(),
        );
      },
      unloadCharacter: (name) async {
        // The hub takes a moment.
        await Future<void>.delayed(const Duration(milliseconds: 20));
        log.add('unload $name');
      },
      createGroove: (_) => null,
    );
    await Future<void>.delayed(openTakes);
    $assistantWindow = host;
  }

  AssistantSwitch switcher() => AssistantSwitch(
    wanted: () async => wanted,
    open: open,
    rest: const Duration(milliseconds: 5),
  );

  testWidgets('one leaves before the other comes, there and back again', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      for (final name in ['Bellamy', 'Hawkin', 'Bellamy', 'Hawkin']) {
        wanted = name;
        await assistants.settle();
        expect($assistantWindow?.characterName, name);
        expect($assistantWindow?.isClosing, isFalse);
      }
      wanted = null;
      await assistants.settle();
      expect($assistantWindow, isNull);
      expect(log, [
        'load Bellamy',
        'unload Bellamy',
        'load Hawkin',
        'unload Hawkin',
        'load Bellamy',
        'unload Bellamy',
        'load Hawkin',
        'unload Hawkin',
      ]);
    });
  });

  testWidgets('the next one comes where the one before it was', (tester) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      wanted = 'Bellamy';
      await assistants.settle();
      await Future<void>.delayed(Duration.zero);
      expect(children.last.place, isNull);
      // Somebody drags it.
      children.last.place = const Offset(310, 90);
      for (final name in ['Hawkin', 'Bellamy']) {
        wanted = name;
        await assistants.settle();
        await Future<void>.delayed(Duration.zero);
        expect(children.last.place, const Offset(310, 90));
      }

      // One that was switched off comes back in its corner.
      wanted = null;
      await assistants.settle();
      wanted = 'Hawkin';
      await assistants.settle();
      await Future<void>.delayed(Duration.zero);
      expect(children.last.place, isNull);
      wanted = null;
      await assistants.settle();
    });
  });

  testWidgets('an error does not keep the next assistant away', (tester) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      wanted = 'Bellamy';
      failure = StateError('no hub');
      await assistants.settle();
      expect($assistantWindow, isNull);

      failure = null;
      wanted = 'Hawkin';
      await assistants.settle();
      expect($assistantWindow?.characterName, 'Hawkin');

      wanted = null;
      await assistants.settle();
    });
  });

  testWidgets('one that is just leaving comes back when it is wanted', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      wanted = 'Hawkin';
      await assistants.settle();
      children.single.leave();
      await Future<void>.delayed(Duration.zero);
      expect($assistantWindow?.isClosing, isTrue);

      await assistants.settle();
      expect($assistantWindow?.isClosing, isFalse);
      expect(log, ['load Hawkin', 'unload Hawkin', 'load Hawkin']);

      wanted = null;
      await assistants.settle();
    });
  });

  testWidgets('one that left while it was opened comes back too', (
    tester,
  ) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      wanted = 'Hawkin';
      openTakes = const Duration(milliseconds: 80);
      final opening = assistants.settle();
      while (children.isEmpty) {
        await Future<void>.delayed(const Duration(milliseconds: 1));
      }
      children.single.leave();
      await opening;
      expect(log, ['load Hawkin', 'unload Hawkin']);

      await assistants.settle();
      expect($assistantWindow?.isClosing, isFalse);

      wanted = null;
      await assistants.settle();
    });
  });

  testWidgets('a burst of changes settles on the last one', (tester) async {
    await tester.runAsync(() async {
      final assistants = switcher();
      for (final name in ['Bellamy', 'Hawkin', 'Bellamy', 'Hawkin']) {
        wanted = name;
        assistants.changed();
      }
      await Future<void>.delayed(const Duration(milliseconds: 100));
      expect($assistantWindow?.characterName, 'Hawkin');
      expect(log, ['load Hawkin']);

      wanted = null;
      await assistants.settle();
    });
  });
}
