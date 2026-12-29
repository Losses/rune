import 'dart:async';
import 'dart:ui' show Offset;

import '../../utils/rune_log.dart';
import 'assistant_window.dart';

/// Opens, closes and exchanges the desktop assistant after its settings.
///
/// Rapid changes settle on the last one: a burst of them becomes one
/// transition, and transitions run one after the other, so that an assistant
/// has left before the next one comes. Every transition reads what is wanted
/// when its turn comes. One that fails does not keep the later ones from
/// running.
class AssistantSwitch {
  /// The name of the character that the settings ask for, or null for none.
  final Future<String?> Function() wanted;

  /// Opens the assistant with this name, unless one is open, where the one before
  /// it was.
  final Future<void> Function(String name, Offset? place) open;

  /// How long the settings have to rest before a transition begins.
  final Duration rest;

  Future<void> _last = Future<void>.value();
  Timer? _resting;

  AssistantSwitch({
    required this.wanted,
    required this.open,
    this.rest = const Duration(milliseconds: 250),
  });

  /// A setting has changed.
  void changed() {
    _resting?.cancel();
    _resting = Timer(rest, () => unawaited(settle()));
  }

  /// Shows what the settings ask for, after the transitions that are on.
  Future<void> settle() => _last = _last.then((_) => _settle());

  Future<void> _settle() async {
    try {
      final name = await wanted();
      final shown = $assistantWindow;
      Offset? place;
      if (shown != null && (shown.isClosing || shown.characterName != name)) {
        await shown.dispose();
        place = shown.place;
        // A child that left while it was being opened is still noted there.
        if ($assistantWindow == shown) $assistantWindow = null;
      }
      if (name != null) await open(name, place);
    } on Object catch (error) {
      warn$('Could not switch the desktop assistant: $error');
    }
  }
}
