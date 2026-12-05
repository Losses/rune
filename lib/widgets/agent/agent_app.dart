import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import '../../utils/l10n.dart';
import '../../utils/rune_log.dart';
import 'agent_bounds.dart';
import 'agent_bubble.dart';
import 'agent_renderer.dart';

/// The widget tree rendered into the agent window: the character drawn from the
/// poses its clock produces, with its bubble opening above it, on a window that
/// stays transparent around them.
///
/// The character answers the pointer: a click toggles the now-playing card, a
/// double click opens the options, and a drag moves the window (through
/// [onDrag]). The bubble's media card reads the shared [status] provider, so the
/// agent shows the same track as the main window.
class AgentApp extends StatelessWidget {
  final Character character;
  final AgentBubbleController bubble;
  final PlaybackStatusProvider status;

  /// The character's box, in logical pixels; the window grows above it for the
  /// bubble.
  final Size characterSize;
  final Locale locale;

  /// Move the window by a pointer delta, in logical pixels.
  final void Function(Offset delta) onDrag;

  /// Whether the agent announces track changes, for the options checkbox.
  final bool Function() announceEnabled;
  final void Function(bool value) onAnnounceChanged;

  const AgentApp({
    super.key,
    required this.character,
    required this.bubble,
    required this.status,
    required this.characterSize,
    required this.locale,
    required this.onDrag,
    required this.announceEnabled,
    required this.onAnnounceChanged,
  });

  @override
  Widget build(BuildContext context) {
    return ChangeNotifierProvider.value(
      value: status,
      child: Localizations(
        locale: locale,
        delegates: AppLocalizations.localizationsDelegates,
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: ListenableBuilder(
            listenable: bubble,
            builder: (context, _) {
              final content = bubble.content;
              final layout = agentWindowLayout(
                characterSize: characterSize,
                bubbleSize: content?.boxSize,
              );
              return Stack(
                children: [
                  Positioned.fromRect(
                    rect: layout.characterBox,
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: () => bubble.toggle(const AgentMediaBubble()),
                      onDoubleTap: () => _showOptions(context),
                      onPanUpdate: (details) => onDrag(details.delta),
                      child: AgentCharacterView(character: character),
                    ),
                  ),
                  if (content != null && layout.bubbleBox != null)
                    Positioned.fromRect(
                      rect: layout.bubbleBox!,
                      child: AgentBubble(content: content),
                    ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }

  void _showOptions(BuildContext context) {
    final s = S.of(context);
    bubble.show(
      AgentOptionsBubble(
        prompt: s.agentOptionsPrompt,
        options: [
          AgentOption(
            label: s.agentOptionDance,
            onChanged: (_) => _play('Bounce'),
          ),
          AgentOption(label: s.agentOptionNap, onChanged: (_) => _play('Sleep')),
          AgentOption(
            label: s.agentOptionAnnounce,
            checkbox: true,
            selected: announceEnabled(),
            onChanged: (value) {
              onAnnounceChanged(value);
              // Re-open so the checkbox shows the new state at once.
              _showOptions(context);
            },
          ),
        ],
      ),
    );
  }

  void _play(String animation) {
    unawaited(_playAsync(animation));
  }

  Future<void> _playAsync(String animation) async {
    try {
      await character.play(animation);
    } on Object catch (error) {
      warn$('Could not queue the agent option $animation: $error');
    }
  }
}