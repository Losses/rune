import 'dart:typed_data';
import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/bindings/bindings.dart' show PlaybackMode, PlaybackState;
import 'package:rune/widgets/assistant/assistant_ipc.dart';

AssistantHostMessage? _hostRoundTrip(AssistantHostMessage message) =>
    AssistantHostMessage.fromJson(
      decodeAssistantIpcLine(encodeAssistantIpcLine(message.toJson()))!,
    );

AssistantChildMessage? _childRoundTrip(AssistantChildMessage message) =>
    AssistantChildMessage.fromJson(
      decodeAssistantIpcLine(
        encodeAssistantIpcLine(message.toJson()),
        requirePrefix: true,
      )!,
    );

void main() {
  group('line framing', () {
    test('a protocol line round-trips through the prefix', () {
      final line = encodeAssistantIpcLine({'type': 'ready'});
      expect(line, startsWith(kAssistantIpcPrefix));
      expect(decodeAssistantIpcLine(line, requirePrefix: true), {
        'type': 'ready',
      });
    });

    test('native log noise on the child stdout is dropped', () {
      expect(
        decodeAssistantIpcLine('(rune:123): Gtk-WARNING **: noise',
            requirePrefix: true),
        isNull,
      );
      expect(decodeAssistantIpcLine('{"type":"ready"}', requirePrefix: true),
          isNull);
    });

    test('plain JSON is accepted on the child stdin', () {
      expect(decodeAssistantIpcLine(' {"type":"shutdown"} '), {
        'type': 'shutdown',
      });
    });

    test('malformed and non-object lines return null instead of throwing', () {
      expect(decodeAssistantIpcLine(''), isNull);
      expect(decodeAssistantIpcLine('{oops'), isNull);
      expect(decodeAssistantIpcLine('[1,2,3]'), isNull);
      expect(decodeAssistantIpcLine('42'), isNull);
      expect(decodeAssistantIpcLine('${kAssistantIpcPrefix}null'), isNull);
    });
  });

  group('float arrays', () {
    test('a float array round-trips as base64', () {
      final values = [0.0, 1.5, -2.25, 100.125];
      final decoded = decodeAssistantFloat32List(
        encodeAssistantFloat32List(values),
      );
      expect(decoded, isA<Float32List>());
      expect(decoded, values);
    });

    test('an empty array round-trips', () {
      expect(decodeAssistantFloat32List(encodeAssistantFloat32List([])),
          isEmpty);
    });
  });

  group('value types', () {
    test('a locale round-trips with script and country', () {
      const locale = Locale.fromSubtags(
        languageCode: 'zh',
        scriptCode: 'Hans',
        countryCode: 'CN',
      );
      final ipc = AssistantIpcLocale.fromLocale(locale);
      expect(
        AssistantIpcLocale.fromJson(ipc.toJson()).toLocale(),
        locale,
      );
    });

    test('a minimal locale omits the optional tags', () {
      final json = AssistantIpcLocale.fromLocale(const Locale('en')).toJson();
      expect(json, {'languageCode': 'en'});
      expect(AssistantIpcLocale.fromJson(json).toLocale(), const Locale('en'));
    });

    test('a theme round-trips with and without an accent', () {
      const themed = AssistantIpcTheme(
        brightness: Brightness.dark,
        accentColor: 0xFF123456,
      );
      final back = AssistantIpcTheme.fromJson(themed.toJson());
      expect(back.brightness, Brightness.dark);
      expect(back.accentColor, 0xFF123456);

      const plain = AssistantIpcTheme(brightness: Brightness.light);
      expect(AssistantIpcTheme.fromJson(plain.toJson()).accentColor, isNull);
    });

    test('a playback snapshot round-trips every field', () {
      const snapshot = AssistantPlaybackSnapshot(
        title: 'Song',
        artist: 'Artist',
        coverArtLocalPath: '/tmp/cover.jpg',
        progressPercentage: 0.5,
        progressSeconds: 30,
        state: PlaybackState.playing,
        playbackMode: PlaybackMode.shuffle,
        trackKey: 'local#1',
        isLiked: true,
      );
      final back = AssistantPlaybackSnapshot.fromJson(snapshot.toJson());
      expect(back.title, 'Song');
      expect(back.artist, 'Artist');
      expect(back.coverArtLocalPath, '/tmp/cover.jpg');
      expect(back.progressPercentage, 0.5);
      expect(back.progressSeconds, 30);
      expect(back.state, PlaybackState.playing);
      expect(back.playbackMode, PlaybackMode.shuffle);
      expect(back.trackKey, 'local#1');
      expect(back.isLiked, isTrue);
    });

    test('an empty snapshot keeps its defaults', () {
      final back = AssistantPlaybackSnapshot.fromJson(
        const AssistantPlaybackSnapshot().toJson(),
      );
      expect(back.state, PlaybackState.stopped);
      expect(back.playbackMode, isNull);
      expect(back.isLiked, isNull);
      expect(back.progressPercentage, 0);
    });
  });

  group('host messages', () {
    test('init round-trips', () {
      final message = AssistantInitMessage(
        characterName: 'Bellamy',
        skin: 'Classic',
        announceEnabled: true,
        locale: AssistantIpcLocale.fromLocale(const Locale('ja')),
        theme: const AssistantIpcTheme(
          brightness: Brightness.dark,
          accentColor: 0xFF0000FF,
        ),
        playback: const AssistantPlaybackSnapshot(title: 'Song'),
        place: const Offset(-12.5, 340),
      );
      final back = _hostRoundTrip(message);
      expect(back, isA<AssistantInitMessage>());
      final init = back! as AssistantInitMessage;
      expect(init.characterName, 'Bellamy');
      expect(init.skin, 'Classic');
      expect(init.announceEnabled, isTrue);
      expect(init.locale.toLocale(), const Locale('ja'));
      expect(init.theme.brightness, Brightness.dark);
      expect(init.playback.title, 'Song');
      expect(init.place, const Offset(-12.5, 340));
    });

    test('frame round-trips its float arrays', () {
      final message = AssistantFrameMessage(
        visible: true,
        facing: -1,
        left: 12,
        top: 34,
        blocks: Float32List.fromList([1, 2, 3]),
        jumps: Float32List.fromList([4.5]),
      );
      final back = _hostRoundTrip(message)! as AssistantFrameMessage;
      expect(back.visible, isTrue);
      expect(back.facing, -1);
      expect(back.left, 12);
      expect(back.top, 34);
      expect(back.blocks, [1, 2, 3]);
      expect(back.jumps, [4.5]);
    });

    test('character events round-trip both kinds', () {
      for (final kind in AssistantCharacterEventKind.values) {
        final back = _hostRoundTrip(AssistantCharacterEventMessage(kind: kind));
        expect((back! as AssistantCharacterEventMessage).kind, kind);
      }
    });

    test('playback round-trips', () {
      final back = _hostRoundTrip(
        const AssistantPlaybackMessage(
          playback: AssistantPlaybackSnapshot(title: 'Song'),
        ),
      )! as AssistantPlaybackMessage;
      expect(back.playback.title, 'Song');
    });

    test('bubble dialogue round-trips text and the empty hide', () {
      final back = _hostRoundTrip(
        const AssistantBubbleDialogueMessage(text: 'Now playing'),
      )! as AssistantBubbleDialogueMessage;
      expect(back.text, 'Now playing');
      final hide = _hostRoundTrip(const AssistantBubbleDialogueMessage(text: ''))!
          as AssistantBubbleDialogueMessage;
      expect(hide.text, isEmpty);
    });

    test('settings round-trip with null fields kept absent', () {
      const message = AssistantSettingsMessage(skin: 'Noir');
      expect(message.toJson().containsKey('announceEnabled'), isFalse);
      final back = _hostRoundTrip(message)! as AssistantSettingsMessage;
      expect(back.skin, 'Noir');
      expect(back.announceEnabled, isNull);
    });

    test('theme round-trips with and without a locale', () {
      final message = AssistantThemeMessage(
        theme: const AssistantIpcTheme(brightness: Brightness.light),
        locale: AssistantIpcLocale.fromLocale(const Locale('en')),
      );
      final back = _hostRoundTrip(message)! as AssistantThemeMessage;
      expect(back.theme.brightness, Brightness.light);
      expect(back.locale!.toLocale(), const Locale('en'));

      final noLocale = _hostRoundTrip(
        const AssistantThemeMessage(
          theme: AssistantIpcTheme(brightness: Brightness.dark),
        ),
      )! as AssistantThemeMessage;
      expect(noLocale.locale, isNull);
    });

    test('shutdown round-trips', () {
      expect(_hostRoundTrip(const AssistantShutdownMessage()),
          isA<AssistantShutdownMessage>());
    });

    test('unknown types and missing fields are dropped', () {
      expect(AssistantHostMessage.fromJson({'type': 'bogus'}), isNull);
      expect(AssistantHostMessage.fromJson({'type': 'init'}), isNull);
      expect(
        AssistantHostMessage.fromJson({'type': 'frame', 'visible': true}),
        isNull,
      );
      expect(
        AssistantHostMessage.fromJson(
          {'type': 'character_event', 'kind': 'explode'},
        ),
        isNull,
      );
    });
  });

  group('child messages', () {
    test('ready and closed round-trip', () {
      expect(_childRoundTrip(const AssistantReadyMessage()),
          isA<AssistantReadyMessage>());
      expect(_childRoundTrip(const AssistantClosedMessage()),
          isA<AssistantClosedMessage>());
    });

    test('the place round-trips', () {
      final back = _childRoundTrip(
        const AssistantPlaceMessage(Offset(1456.5, -20)),
      )! as AssistantPlaceMessage;
      expect(back.place, const Offset(1456.5, -20));
    });

    test('play animation round-trips', () {
      final back = _childRoundTrip(
        const AssistantPlayAnimationMessage(animation: 'Bounce'),
      )! as AssistantPlayAnimationMessage;
      expect(back.animation, 'Bounce');
    });

    test('set announce and set skin round-trip', () {
      final announce = _childRoundTrip(
        const AssistantSetAnnounceMessage(enabled: false),
      )! as AssistantSetAnnounceMessage;
      expect(announce.enabled, isFalse);
      final skin = _childRoundTrip(const AssistantSetSkinMessage(skin: 'Noir'))!
          as AssistantSetSkinMessage;
      expect(skin.skin, 'Noir');
    });

    test('every playback action round-trips', () {
      for (final action in AssistantPlaybackAction.values) {
        final back = _childRoundTrip(
          AssistantPlaybackActionMessage(action: action),
        )! as AssistantPlaybackActionMessage;
        expect(back.action, action);
        expect(back.mode, isNull);
      }
      final mode = _childRoundTrip(
        const AssistantPlaybackActionMessage(
          action: AssistantPlaybackAction.mode,
          mode: PlaybackMode.repeatOne,
        ),
      )! as AssistantPlaybackActionMessage;
      expect(mode.mode, PlaybackMode.repeatOne);
    });

    test('toggle liked round-trips', () {
      final back = _childRoundTrip(const AssistantToggleLikedMessage(liked: true))!
          as AssistantToggleLikedMessage;
      expect(back.liked, isTrue);
    });

    test('unknown types and actions are dropped', () {
      expect(AssistantChildMessage.fromJson({'type': 'bogus'}), isNull);
      expect(
        AssistantChildMessage.fromJson(
          {'type': 'playback_action', 'action': 'explode'},
        ),
        isNull,
      );
      expect(AssistantChildMessage.fromJson({'type': 'set_skin'}), isNull);
    });
  });
}