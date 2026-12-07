import 'dart:async';

import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import 'assistant_bubble.dart';

/// Reading speed used to time track-announcement dialogue bubbles, matching the
/// character runtime's speech duration without occupying its animation queue.
const double _kAnnounceCharsPerSecond = 15.0;
const double _kMinAnnounceSeconds = 4.0;
const double _kMaxAnnounceSeconds = 30.0;

/// Announces each new track in the assistant's bubble, the way the Microsoft Agent
/// character speaks a balloon.
///
/// A track change is the playing [PlaybackStatusProvider.playbackStatus]'s item
/// changing. While the announce setting is on, the announcer shows the line in a
/// dialogue bubble and hides it again after a reading-time delay without blocking
/// the character's animation queue, so the character keeps grooving to the music.
/// The injected getters stand in for the stored setting and the app locale in tests.
class AssistantAnnouncer {
  final PlaybackStatusProvider _status;
  final AssistantBubbleController _bubble;
  final bool Function() _enabled;
  final AppLocalizations Function() _l10n;
  final Duration Function(String text) _durationFor;

  String? _lastItem;
  Timer? _hideTimer;
  bool _disposed = false;

  /// Start watching [status] for track changes on behalf of [character].
  AssistantAnnouncer({
    Character? character,
    required PlaybackStatusProvider status,
    required AssistantBubbleController bubble,
    required bool Function() enabled,
    required AppLocalizations Function() l10n,
    Duration Function(String text)? durationFor,
  }) : _status = status,
       _bubble = bubble,
       _enabled = enabled,
       _l10n = l10n,
       _durationFor = durationFor ?? defaultAnnounceDuration,
       _lastItem = status.playbackStatus.item {
    _status.addListener(_onStatus);
    _bubble.addListener(_onBubble);
  }

  /// How long a track announcement bubble stays visible for [text].
  static Duration defaultAnnounceDuration(String text) {
    final seconds = (text.length / _kAnnounceCharsPerSecond).clamp(
      _kMinAnnounceSeconds,
      _kMaxAnnounceSeconds,
    );
    return Duration(milliseconds: (seconds * 1000).ceil());
  }

  /// Stop watching. Safe to call more than once.
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _status.removeListener(_onStatus);
    _bubble.removeListener(_onBubble);
    _hideTimer?.cancel();
    _hideTimer = null;
  }

  void _onBubble() {
    if (_bubble.content is! AssistantDialogueBubble) {
      _hideTimer?.cancel();
      _hideTimer = null;
    }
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
    _hideTimer?.cancel();
    _hideTimer = Timer(_durationFor(text), () {
      if (_disposed) return;
      if (_bubble.content is AssistantDialogueBubble) _bubble.hide();
    });
  }
}