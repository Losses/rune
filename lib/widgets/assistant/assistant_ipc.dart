import 'dart:convert';
import 'dart:typed_data';
import 'dart:ui';

import '../../bindings/bindings.dart' show PlaybackMode, PlaybackState;

/// The marker every protocol line carries on the child's stdout, so stray
/// native GTK/AppKit/Flutter engine output can never corrupt JSON parsing.
const String kAssistantIpcPrefix = 'RUNE_IPC:';

/// Encode one protocol message as an NDJSON line (without the newline).
String encodeAssistantIpcLine(Map<String, Object?> message) =>
    '$kAssistantIpcPrefix${jsonEncode(message)}';

/// Decode one NDJSON line into a JSON map, or null when the line is noise.
///
/// With [requirePrefix] (the child's stdout, where native logs share the
/// stream) a line without [kAssistantIpcPrefix] is ignored. Without it (the
/// parent's writes to the child's stdin) plain JSON lines are accepted too.
/// Malformed JSON and non-object payloads return null instead of throwing.
Map<String, Object?>? decodeAssistantIpcLine(
  String line, {
  bool requirePrefix = false,
}) {
  var text = line.trim();
  if (text.startsWith(kAssistantIpcPrefix)) {
    text = text.substring(kAssistantIpcPrefix.length).trim();
  } else if (requirePrefix) {
    return null;
  }
  if (text.isEmpty || !text.startsWith('{')) return null;
  try {
    final decoded = jsonDecode(text);
    return decoded is Map<String, Object?> ? decoded : null;
  } on FormatException {
    return null;
  }
}

/// Pack a float array as base64 of its little-endian IEEE-754 bytes.
String encodeAssistantFloat32List(List<double> values) =>
    base64Encode(Float32List.fromList(values).buffer.asUint8List());

/// Unpack [encodeAssistantFloat32List]'s output. Throws [FormatException] on
/// malformed base64; the message parsers turn that into a dropped line.
Float32List decodeAssistantFloat32List(String encoded) {
  final bytes = base64Decode(encoded);
  return bytes.buffer.asFloat32List(bytes.offsetInBytes, bytes.length ~/ 4);
}

/// A locale as it crosses the process boundary.
class AssistantIpcLocale {
  final String languageCode;
  final String? scriptCode;
  final String? countryCode;

  const AssistantIpcLocale({
    required this.languageCode,
    this.scriptCode,
    this.countryCode,
  });

  factory AssistantIpcLocale.fromLocale(Locale locale) => AssistantIpcLocale(
    languageCode: locale.languageCode,
    scriptCode: locale.scriptCode,
    countryCode: locale.countryCode,
  );

  Locale toLocale() => Locale.fromSubtags(
    languageCode: languageCode,
    scriptCode: scriptCode,
    countryCode: countryCode,
  );

  Map<String, Object?> toJson() => {
    'languageCode': languageCode,
    if (scriptCode != null) 'scriptCode': scriptCode,
    if (countryCode != null) 'countryCode': countryCode,
  };

  static AssistantIpcLocale fromJson(Map<String, Object?> json) =>
      AssistantIpcLocale(
        languageCode: json['languageCode'] as String,
        scriptCode: json['scriptCode'] as String?,
        countryCode: json['countryCode'] as String?,
      );
}

/// The theme the assistant renders with: the effective brightness the main
/// window resolved (app override or platform) and the accent color's ARGB.
class AssistantIpcTheme {
  final Brightness brightness;
  final int? accentColor;

  const AssistantIpcTheme({required this.brightness, this.accentColor});

  Map<String, Object?> toJson() => {
    'brightness': brightness.name,
    'accentColor': accentColor,
  };

  static AssistantIpcTheme fromJson(Map<String, Object?> json) =>
      AssistantIpcTheme(
        brightness: Brightness.values.byName(json['brightness'] as String),
        accentColor: (json['accentColor'] as num?)?.toInt(),
      );
}

/// One playback snapshot the main process forwards. The cover path is already
/// resolved to a local file and the like state already read, so the assistant
/// process never calls the Rust hub.
class AssistantPlaybackSnapshot {
  final String? title;
  final String? artist;
  final String? coverArtLocalPath;
  final double progressPercentage;
  final double progressSeconds;
  final PlaybackState state;
  final PlaybackMode? playbackMode;

  /// A stable identifier of the playing item, so the child knows when the
  /// track changes.
  final String? trackKey;

  /// The playing item's like state, or null when unknown or not likeable.
  final bool? isLiked;

  const AssistantPlaybackSnapshot({
    this.title,
    this.artist,
    this.coverArtLocalPath,
    this.progressPercentage = 0,
    this.progressSeconds = 0,
    this.state = PlaybackState.stopped,
    this.playbackMode,
    this.trackKey,
    this.isLiked,
  });

  Map<String, Object?> toJson() => {
    'title': title,
    'artist': artist,
    'coverArtLocalPath': coverArtLocalPath,
    'progressPercentage': progressPercentage,
    'progressSeconds': progressSeconds,
    'state': state.name,
    'playbackMode': playbackMode?.name,
    'trackKey': trackKey,
    'isLiked': isLiked,
  };

  static AssistantPlaybackSnapshot fromJson(
    Map<String, Object?> json,
  ) => AssistantPlaybackSnapshot(
    title: json['title'] as String?,
    artist: json['artist'] as String?,
    coverArtLocalPath: json['coverArtLocalPath'] as String?,
    progressPercentage: (json['progressPercentage'] as num? ?? 0).toDouble(),
    progressSeconds: (json['progressSeconds'] as num? ?? 0).toDouble(),
    state: PlaybackState.values.byName(json['state'] as String? ?? 'stopped'),
    playbackMode: json['playbackMode'] == null
        ? null
        : PlaybackMode.values.byName(json['playbackMode'] as String),
    trackKey: json['trackKey'] as String?,
    isLiked: json['isLiked'] as bool?,
  );
}

/// Whether a `character_event` shows or hides the character.
enum AssistantCharacterEventKind { show, hide }

/// A transport control the child asks the main process to run.
enum AssistantPlaybackAction { playPause, previous, next, mode }

Map<String, Object?> _placeToJson(Offset place) => {
  'x': place.dx,
  'y': place.dy,
};

Offset _placeFromJson(Map<String, Object?> json) =>
    Offset((json['x'] as num).toDouble(), (json['y'] as num).toDouble());

/// Messages the main process sends to the assistant process over stdin.
sealed class AssistantHostMessage {
  const AssistantHostMessage();

  Map<String, Object?> toJson();

  /// Parse a decoded JSON map, or null when the type or a field is unknown.
  static AssistantHostMessage? fromJson(Map<String, Object?> json) {
    try {
      return switch (json['type']) {
        'init' => AssistantInitMessage(
          characterName: json['characterName'] as String,
          skin: json['skin'] as String,
          announceEnabled: json['announceEnabled'] as bool,
          locale: AssistantIpcLocale.fromJson(
            json['locale'] as Map<String, Object?>,
          ),
          theme: AssistantIpcTheme.fromJson(
            json['theme'] as Map<String, Object?>,
          ),
          playback: AssistantPlaybackSnapshot.fromJson(
            json['playback'] as Map<String, Object?>,
          ),
          place: switch (json['place']) {
            final Map<String, Object?> place => _placeFromJson(place),
            _ => null,
          },
        ),
        'frame' => AssistantFrameMessage(
          visible: json['visible'] as bool,
          facing: (json['facing'] as num).toInt(),
          left: (json['left'] as num).toDouble(),
          top: (json['top'] as num).toDouble(),
          blocks: decodeAssistantFloat32List(json['blocks'] as String),
          jumps: decodeAssistantFloat32List(json['jumps'] as String),
        ),
        'music' => AssistantMusicMessage(
          signal: decodeAssistantFloat32List(json['signal'] as String),
          heardAt: json['heard_at'] as int,
        ),
        'character_event' => AssistantCharacterEventMessage(
          kind: AssistantCharacterEventKind.values.byName(
            json['kind'] as String,
          ),
        ),
        'playback' => AssistantPlaybackMessage(
          playback: AssistantPlaybackSnapshot.fromJson(
            json['playback'] as Map<String, Object?>,
          ),
        ),
        'bubble_dialogue' => AssistantBubbleDialogueMessage(
          text: json['text'] as String,
        ),
        'settings' => AssistantSettingsMessage(
          skin: json['skin'] as String?,
          announceEnabled: json['announceEnabled'] as bool?,
        ),
        'theme' => AssistantThemeMessage(
          theme: AssistantIpcTheme.fromJson(
            json['theme'] as Map<String, Object?>,
          ),
          locale: json['locale'] == null
              ? null
              : AssistantIpcLocale.fromJson(
                  json['locale'] as Map<String, Object?>,
                ),
        ),
        'shutdown' => const AssistantShutdownMessage(),
        _ => null,
      };
    } on Object {
      return null;
    }
  }
}

/// The first message: everything the child needs to boot its window.
class AssistantInitMessage extends AssistantHostMessage {
  final String characterName;
  final String skin;
  final bool announceEnabled;
  final AssistantIpcLocale locale;
  final AssistantIpcTheme theme;
  final AssistantPlaybackSnapshot playback;

  /// Where the assistant before this one was (see [AssistantPlaceMessage]), or
  /// null when there was none.
  final Offset? place;

  const AssistantInitMessage({
    required this.characterName,
    required this.skin,
    required this.announceEnabled,
    required this.locale,
    required this.theme,
    required this.playback,
    this.place,
  });

  @override
  Map<String, Object?> toJson() => {
    'type': 'init',
    'characterName': characterName,
    'skin': skin,
    'announceEnabled': announceEnabled,
    'locale': locale.toJson(),
    'theme': theme.toJson(),
    'playback': playback.toJson(),
    if (place case final place?) 'place': _placeToJson(place),
  };
}

/// One pose tick from the character runtime in the main process.
class AssistantFrameMessage extends AssistantHostMessage {
  final bool visible;
  final int facing;
  final double left;
  final double top;
  final Float32List blocks;
  final Float32List jumps;

  const AssistantFrameMessage({
    required this.visible,
    required this.facing,
    required this.left,
    required this.top,
    required this.blocks,
    required this.jumps,
  });

  @override
  Map<String, Object?> toJson() => {
    'type': 'frame',
    'visible': visible,
    'facing': facing,
    'left': left,
    'top': top,
    'blocks': encodeAssistantFloat32List(blocks),
    'jumps': encodeAssistantFloat32List(jumps),
  };
}

/// The music as the visualizer hears it (`VisualizerMusicSignal.music`), for
/// a character that dances in the assistant process.
class AssistantMusicMessage extends AssistantHostMessage {
  final Float32List signal;

  /// When it was heard, in microseconds since the epoch. Both processes read the
  /// same clock, so the assistant knows how old the music is.
  final int heardAt;

  const AssistantMusicMessage({required this.signal, required this.heardAt});

  @override
  Map<String, Object?> toJson() => {
    'type': 'music',
    'signal': encodeAssistantFloat32List(signal),
    'heard_at': heardAt,
  };
}

/// The character's host-driven show or hide, playing the presence envelope.
class AssistantCharacterEventMessage extends AssistantHostMessage {
  final AssistantCharacterEventKind kind;

  const AssistantCharacterEventMessage({required this.kind});

  @override
  Map<String, Object?> toJson() => {
    'type': 'character_event',
    'kind': kind.name,
  };
}

/// A refreshed playback snapshot.
class AssistantPlaybackMessage extends AssistantHostMessage {
  final AssistantPlaybackSnapshot playback;

  const AssistantPlaybackMessage({required this.playback});

  @override
  Map<String, Object?> toJson() => {
    'type': 'playback',
    'playback': playback.toJson(),
  };
}

/// A track announcement line. An empty text hides the dialogue bubble again.
class AssistantBubbleDialogueMessage extends AssistantHostMessage {
  final String text;

  const AssistantBubbleDialogueMessage({required this.text});

  @override
  Map<String, Object?> toJson() => {'type': 'bubble_dialogue', 'text': text};
}

/// A live settings change; null fields keep their current value.
class AssistantSettingsMessage extends AssistantHostMessage {
  final String? skin;
  final bool? announceEnabled;

  const AssistantSettingsMessage({this.skin, this.announceEnabled});

  @override
  Map<String, Object?> toJson() => {
    'type': 'settings',
    if (skin != null) 'skin': skin,
    if (announceEnabled != null) 'announceEnabled': announceEnabled,
  };
}

/// A theme or locale change in the main window.
class AssistantThemeMessage extends AssistantHostMessage {
  final AssistantIpcTheme theme;
  final AssistantIpcLocale? locale;

  const AssistantThemeMessage({required this.theme, this.locale});

  @override
  Map<String, Object?> toJson() => {
    'type': 'theme',
    'theme': theme.toJson(),
    if (locale != null) 'locale': locale!.toJson(),
  };
}

/// Play the exit presence animation and exit cleanly with code 0.
class AssistantShutdownMessage extends AssistantHostMessage {
  const AssistantShutdownMessage();

  @override
  Map<String, Object?> toJson() => {'type': 'shutdown'};
}

/// Messages the assistant process sends to the main process over stdout.
sealed class AssistantChildMessage {
  const AssistantChildMessage();

  Map<String, Object?> toJson();

  /// Parse a decoded JSON map, or null when the type or a field is unknown.
  static AssistantChildMessage? fromJson(Map<String, Object?> json) {
    try {
      return switch (json['type']) {
        'ready' => const AssistantReadyMessage(),
        'play_animation' => AssistantPlayAnimationMessage(
          animation: json['animation'] as String,
        ),
        'set_announce' => AssistantSetAnnounceMessage(
          enabled: json['enabled'] as bool,
        ),
        'set_skin' => AssistantSetSkinMessage(skin: json['skin'] as String),
        'playback_action' => AssistantPlaybackActionMessage(
          action: switch (json['action']) {
            'play_pause' => AssistantPlaybackAction.playPause,
            'previous' => AssistantPlaybackAction.previous,
            'next' => AssistantPlaybackAction.next,
            'mode' => AssistantPlaybackAction.mode,
            _ => throw FormatException('unknown action ${json['action']}'),
          },
          mode: json['mode'] == null
              ? null
              : PlaybackMode.values.byName(json['mode'] as String),
        ),
        'toggle_liked' => AssistantToggleLikedMessage(
          liked: json['liked'] as bool,
        ),
        'place' => AssistantPlaceMessage(_placeFromJson(json)),
        'closed' => const AssistantClosedMessage(),
        _ => null,
      };
    } on Object {
      return null;
    }
  }
}

/// The child window is initialized and ready to receive frames.
class AssistantReadyMessage extends AssistantChildMessage {
  const AssistantReadyMessage();

  @override
  Map<String, Object?> toJson() => {'type': 'ready'};
}

/// Run a catalog animation on the main process's character.
class AssistantPlayAnimationMessage extends AssistantChildMessage {
  final String animation;

  const AssistantPlayAnimationMessage({required this.animation});

  @override
  Map<String, Object?> toJson() => {
    'type': 'play_animation',
    'animation': animation,
  };
}

/// The options bubble's announce checkbox changed.
class AssistantSetAnnounceMessage extends AssistantChildMessage {
  final bool enabled;

  const AssistantSetAnnounceMessage({required this.enabled});

  @override
  Map<String, Object?> toJson() => {'type': 'set_announce', 'enabled': enabled};
}

/// The options bubble's skin choice changed.
class AssistantSetSkinMessage extends AssistantChildMessage {
  final String skin;

  const AssistantSetSkinMessage({required this.skin});

  @override
  Map<String, Object?> toJson() => {'type': 'set_skin', 'skin': skin};
}

/// A media bubble transport control was pressed.
class AssistantPlaybackActionMessage extends AssistantChildMessage {
  final AssistantPlaybackAction action;
  final PlaybackMode? mode;

  const AssistantPlaybackActionMessage({required this.action, this.mode});

  @override
  Map<String, Object?> toJson() => {
    'type': 'playback_action',
    'action': switch (action) {
      AssistantPlaybackAction.playPause => 'play_pause',
      AssistantPlaybackAction.previous => 'previous',
      AssistantPlaybackAction.next => 'next',
      AssistantPlaybackAction.mode => 'mode',
    },
    if (mode != null) 'mode': mode!.name,
  };
}

/// The media bubble's heart was pressed.
class AssistantToggleLikedMessage extends AssistantChildMessage {
  final bool liked;

  const AssistantToggleLikedMessage({required this.liked});

  @override
  Map<String, Object?> toJson() => {'type': 'toggle_liked', 'liked': liked};
}

/// Where the assistant window is when it leaves: its top left in desktop units
/// (see `AssistantDisplay`).
class AssistantPlaceMessage extends AssistantChildMessage {
  final Offset place;

  const AssistantPlaceMessage(this.place);

  @override
  Map<String, Object?> toJson() => {'type': 'place', ..._placeToJson(place)};
}

/// The user closed the assistant window.
class AssistantClosedMessage extends AssistantChildMessage {
  const AssistantClosedMessage();

  @override
  Map<String, Object?> toJson() => {'type': 'closed'};
}
