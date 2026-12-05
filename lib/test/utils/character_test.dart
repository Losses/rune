import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rinf/rinf.dart';

import '../../bindings/bindings.dart';
import '../../utils/api/character.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/character.dart';

Uint64 _u64(int value) => Uint64.fromBigInt(BigInt.from(value));

void main() {
  group('character api', () {
    test('a command reply resolves on the matching call id and character', () async {
      final responses =
          StreamController<RustSignalPack<CharacterCommandResponse>>.broadcast();
      final failures = StreamController<RequestFailedResponse>.broadcast();
      addTearDown(responses.close);
      addTearDown(failures.close);
      final sent = <CharacterCommandRequest>[];

      final pending = sendCharacterCommandWithStreams(
        'Bellamy',
        const CharacterCommandPlay(animation: 'Bounce'),
        responses: responses.stream,
        failures: failures.stream,
        sendRequest: sent.add,
      );
      await Future<void>.delayed(Duration.zero);

      expect(sent.single.character, 'Bellamy');
      expect(sent.single.command, const CharacterCommandPlay(animation: 'Bounce'));
      expect(sent.single.callId, isNotNull);

      responses.add(
        RustSignalPack(
          CharacterCommandResponse(
            character: 'Bellamy',
            requestId: _u64(7),
            callId: sent.single.callId,
          ),
          Uint8List(0),
        ),
      );

      final response = await pending;
      expect(response.requestId?.toInt(), 7);
    });

    test('a reply for another character is ignored', () async {
      final responses =
          StreamController<RustSignalPack<CharacterCommandResponse>>.broadcast();
      final failures = StreamController<RequestFailedResponse>.broadcast();
      addTearDown(responses.close);
      addTearDown(failures.close);
      final sent = <CharacterCommandRequest>[];

      final pending = sendCharacterCommandWithStreams(
        'Bellamy',
        const CharacterCommandShow(),
        responses: responses.stream,
        failures: failures.stream,
        sendRequest: sent.add,
      );
      await Future<void>.delayed(Duration.zero);

      responses.add(
        RustSignalPack(
          CharacterCommandResponse(
            character: 'Other',
            requestId: _u64(1),
            callId: sent.single.callId,
          ),
          Uint8List(0),
        ),
      );
      responses.add(
        RustSignalPack(
          CharacterCommandResponse(
            character: 'Bellamy',
            requestId: _u64(9),
            callId: sent.single.callId,
          ),
          Uint8List(0),
        ),
      );

      final response = await pending;
      expect(response.requestId?.toInt(), 9);
    });

    test('a matching failure throws RequestFailure', () async {
      final responses =
          StreamController<RustSignalPack<CharacterCommandResponse>>.broadcast();
      final failures = StreamController<RequestFailedResponse>.broadcast();
      addTearDown(responses.close);
      addTearDown(failures.close);
      final sent = <CharacterCommandRequest>[];

      final pending = sendCharacterCommandWithStreams(
        'Bellamy',
        const CharacterCommandShow(),
        responses: responses.stream,
        failures: failures.stream,
        sendRequest: sent.add,
      );
      await Future<void>.delayed(Duration.zero);

      failures.add(
        RequestFailedResponse(
          request: 'CharacterCommandRequest',
          callId: sent.single.callId,
          kind: RequestErrorKind.notFound,
          detail: 'the character Bellamy is not loaded',
        ),
      );

      await expectLater(pending, throwsA(isA<RequestFailure>()));
    });

    test('a status read returns the snapshot', () async {
      final responses =
          StreamController<RustSignalPack<CharacterStatusResponse>>.broadcast();
      final failures = StreamController<RequestFailedResponse>.broadcast();
      addTearDown(responses.close);
      addTearDown(failures.close);
      final sent = <CharacterStatusRequest>[];

      final pending = fetchCharacterStatusWithStreams(
        'Bellamy',
        responses: responses.stream,
        failures: failures.stream,
        sendRequest: sent.add,
      );
      await Future<void>.delayed(Duration.zero);

      responses.add(
        RustSignalPack(
          CharacterStatusResponse(
            character: 'Bellamy',
            visible: true,
            left: 10,
            top: 20,
            idleOn: true,
            state: CharacterState.idle,
            runningId: null,
            waitingId: null,
            queuedIds: const [],
            animations: const ['Bounce', 'Nod'],
            callId: sent.single.callId,
          ),
          Uint8List(0),
        ),
      );

      final status = await pending;
      expect(status.visible, isTrue);
      expect(status.left, 10);
      expect(status.animations, ['Bounce', 'Nod']);
    });
  });

  group('Character', () {
    Character fake(
      List<CharacterCommand> sent, {
      Uint64? requestId,
    }) {
      return Character.withStreams(
        'Bellamy',
        send: (command) async {
          sent.add(command);
          return CharacterCommandResponse(
            character: 'Bellamy',
            requestId: requestId,
            callId: null,
          );
        },
        status: () async => CharacterStatusResponse(
          character: 'Bellamy',
          visible: false,
          left: 0,
          top: 0,
          idleOn: true,
          state: CharacterState.idle,
          runningId: null,
          waitingId: null,
          queuedIds: const [],
          animations: const ['Bounce'],
          callId: null,
        ),
        events: const Stream.empty(),
        frames: const Stream.empty(),
      );
    }

    test('play queues the animation and returns its handle', () async {
      final sent = <CharacterCommand>[];
      final request = await fake(sent, requestId: _u64(5)).play('Bounce');
      expect(request.id, 5);
      expect(sent.single, const CharacterCommandPlay(animation: 'Bounce'));
    });

    test('speak and think carry their text', () async {
      final sent = <CharacterCommand>[];
      final character = fake(sent, requestId: _u64(1));
      await character.speak('hello');
      await character.think('hmm');
      expect(sent[0], const CharacterCommandSpeak(text: 'hello'));
      expect(sent[1], const CharacterCommandThink(text: 'hmm'));
    });

    test('moveTo and gestureAt carry their point', () async {
      final sent = <CharacterCommand>[];
      final character = fake(sent, requestId: _u64(1));
      await character.moveTo(1, 2);
      await character.gestureAt(3, 4);
      final move = sent[0] as CharacterCommandMoveTo;
      expect(move.x, 1);
      expect(move.y, 2);
      final gesture = sent[1] as CharacterCommandGestureAt;
      expect(gesture.x, 3);
      expect(gesture.y, 4);
    });

    test('wait and stop carry the target handle as a u64', () async {
      final sent = <CharacterCommand>[];
      final character = fake(sent, requestId: _u64(1));
      await character.wait(const CharacterRequest(8));
      await character.stop(const CharacterRequest(3));
      expect((sent[0] as CharacterCommandWait).target.toInt(), 8);
      expect((sent[1] as CharacterCommandStop).id.toInt(), 3);
    });

    test('stopAll carries the kind filter', () async {
      final sent = <CharacterCommand>[];
      await fake(sent).stopAll(filter: CharacterRequestType.speak);
      expect(
        (sent.single as CharacterCommandStopAll).filter,
        CharacterRequestType.speak,
      );
    });

    test('show, hide and setIdleOn queue no request', () async {
      final sent = <CharacterCommand>[];
      final character = fake(sent);
      await character.show();
      await character.hide();
      await character.setIdleOn(false);
      expect(sent[0], const CharacterCommandShow());
      expect(sent[1], const CharacterCommandHide());
      expect(sent[2], const CharacterCommandSetIdleOn(on: false));
    });

    test('a queuing method throws when the host queues nothing', () async {
      final sent = <CharacterCommand>[];
      await expectLater(fake(sent).play('Bounce'), throwsStateError);
    });

    test('status reads through the injected reader', () async {
      final status = await fake(<CharacterCommand>[]).status();
      expect(status.animations, ['Bounce']);
    });
  });

  group('Characters', () {
    test('load sends Load and returns the character handle', () async {
      final sent = <(String, CharacterCommand)>[];
      final characters = Characters.withSender((name, command) async {
        sent.add((name, command));
        return CharacterCommandResponse(
          character: name,
          requestId: null,
          callId: null,
        );
      });
      final character = await characters.load('Bellamy');
      expect(character.name, 'Bellamy');
      expect(sent.single.$1, 'Bellamy');
      expect(sent.single.$2, const CharacterCommandLoad());
    });

    test('unload sends Unload', () async {
      final sent = <(String, CharacterCommand)>[];
      final characters = Characters.withSender((name, command) async {
        sent.add((name, command));
        return CharacterCommandResponse(
          character: name,
          requestId: null,
          callId: null,
        );
      });
      await characters.unload('Bellamy');
      expect(sent.single.$2, const CharacterCommandUnload());
    });
  });
}