import 'dart:async';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import '../../utils/rune_log.dart';
import 'assistant_bubble.dart';

/// Announces each new track in the assistant's bubble, the way the Microsoft Agent
/// character speaks a balloon.
///
/// A track change is the playing [PlaybackStatusProvider.playbackStatus]'s item
/// changing. While the announce setting is on, the announcer shows the line in a
/// dialogue bubble and queues the character's speak request; the bubble hides
/// again when that request completes. The injected getters stand in for the
/// stored setting and the app locale in tests.
class AssistantAnnouncer {
  final Character _character;
  final PlaybackStatusProvider _status;
  final AssistantBubbleController _bubble;
  final bool Function() _enabled;
  final AppLocalizations Function() _l10n;

  String? _lastItem;
  int? _pendingSpeak;
  StreamSubscription<CharacterEvent>? _events;
  bool _disposed = false;

  /// Start watching [status] for track changes on behalf of [character].
  AssistantAnnouncer({
    required Character character,
    required PlaybackStatusProvider status,
    required AssistantBubbleController bubble,
    required bool Function() enabled,
    required AppLocalizations Function() l10n,
    Stream<CharacterEvent>? events,
  }) : _character = character,
       _status = status,
       _bubble = bubble,
       _enabled = enabled,
       _l10n = l10n,
       _lastItem = status.playbackStatus.item {
    _status.addListener(_onStatus);
    _events = (events ?? character.events).listen(_onEvent);
  }

  /// Stop watching. Safe to call more than once.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _status.removeListener(_onStatus);
    _events?.cancel();
  }

  void _onStatus() {
    if (_disposed) return;
    final playback = _status.playbackStatus;
    final item = playback.item;
    if (item == _lastItem) return;
    _lastItem = item;
    if (item == null || !_enabled()) return;
    final title = playback.title;
    if (title == null || title.isEmpty) return;
    final artist = playback.artist;
    final s = _l10n();
    final text = artist == null || artist.isEmpty
        ? s.assistantAnnounceTrackNoArtist(title)
        : s.assistantAnnounceTrack(title, artist);
    _bubble.show(AssistantDialogueBubble(text));
    unawaited(_speak(text));
  }

  Future<void> _speak(String text) async {
    try {
      final request = await _character.speak(text);
      if (_disposed) return;
      _pendingSpeak = request.id;
    } on Object catch (error) {
      warn$('Could not queue the assistant track announcement: $error');
    }
  }

  void _onEvent(CharacterEvent event) {
    if (_disposed) return;
    if (event is CharacterEventRequestComplete &&
        event.id.toInt() == _pendingSpeak) {
      _pendingSpeak = null;
      if (_bubble.content is AssistantDialogueBubble) _bubble.hide();
    }
  }
}