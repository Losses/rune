import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart' show FluentTheme;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../config/theme.dart';
import '../../l10n/app_localizations.dart';
import '../../providers/status.dart';
import '../../utils/character.dart';
import '../../utils/l10n.dart';
import '../../utils/rune_log.dart';
import '../ax_reveal/widgets/reveal_effect_context.dart';
import 'assistant_bellamy.dart';
import 'assistant_bounds.dart';
import 'assistant_bubble.dart';
import 'assistant_renderer.dart';

/// The widget tree rendered into the assistant window: the character drawn from the
/// poses its clock produces, with its bubble opening above it, on a window that
/// stays transparent around them.
///
/// The character answers the pointer: a click toggles the now-playing card, a
/// double click opens the options, and a drag moves the window (through
/// [onDrag]). The bubble's media card reads the shared [status] provider, so the
/// assistant shows the same track as the main window.
class AssistantApp extends StatelessWidget {
  final Character character;
  final AssistantBubbleController bubble;
  final PlaybackStatusProvider status;

  /// The character's box, in logical pixels; the window grows above it for the
  /// bubble.
  final Size characterSize;
  final Locale locale;

  /// Move the window by a pointer delta, in logical pixels.
  final void Function(Offset delta) onDrag;

  /// Whether the assistant announces track changes, for the options checkbox.
  final bool Function() announceEnabled;
  final void Function(bool value) onAnnounceChanged;

  /// The outfit the sheep wears, and the write-back for the skin option.
  final ValueListenable<BellamySkin> skin;
  final void Function(String name) onSkinChanged;

  const AssistantApp({
    super.key,
    required this.character,
    required this.bubble,
    required this.status,
    required this.characterSize,
    required this.locale,
    required this.onDrag,
    required this.announceEnabled,
    required this.onAnnounceChanged,
    required this.skin,
    required this.onSkinChanged,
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
            listenable: appTheme,
            builder: (context, _) {
              // The side view sits outside the main app's FluentApp and reveal
              // coordinator, so it carries its own theme and reveal context.
              return FluentTheme(
                data: appTheme.themeData(
                  WidgetsBinding.instance.platformDispatcher.platformBrightness,
                ),
                child: RevealEffectContext(
                  child: ListenableBuilder(
                    listenable: bubble,
                    builder: (context, _) {
                      final content = bubble.content;
                      final layout = assistantWindowLayout(
                        characterSize: characterSize,
                        bubbleSize: content?.boxSize,
                      );
                      return Stack(
                        children: [
                          Positioned.fromRect(
                            rect: layout.characterBox,
                            child: GestureDetector(
                              behavior: HitTestBehavior.opaque,
                              onTap: () =>
                                  bubble.toggle(const AssistantMediaBubble()),
                              onDoubleTap: () => _showOptions(context),
                              onPanUpdate: (details) => onDrag(details.delta),
                              child: AssistantCharacterView(
                                character: character,
                                skin: skin,
                              ),
                            ),
                          ),
                          if (content != null && layout.bubbleBox != null)
                            Positioned.fromRect(
                              rect: layout.bubbleBox!,
                              child: AssistantBubble(
                                content: content,
                                tailX:
                                    layout.tailTipX - layout.bubbleBox!.left,
                              ),
                            ),
                        ],
                      );
                    },
                  ),
                ),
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
      AssistantOptionsBubble(
        prompt: s.assistantOptionsPrompt,
        options: [
          AssistantOption(
            label: s.assistantOptionDance,
            onChanged: (_) => _play('Bounce'),
          ),
          AssistantOption(label: s.assistantOptionNap, onChanged: (_) => _play('Sleep')),
          AssistantOption(
            label: s.assistantOptionAnnounce,
            checkbox: true,
            selected: announceEnabled(),
            onChanged: (value) {
              onAnnounceChanged(value);
              // Re-open so the checkbox shows the new state at once.
              _showOptions(context);
            },
          ),
          AssistantOption(
            label: s.assistantOptionSkin(skin.value.name),
            onChanged: (_) {
              final skins = kBellamySkins;
              final at = skins.indexWhere((entry) => entry.name == skin.value.name);
              final next = skins[(at + 1) % skins.length];
              onSkinChanged(next.name);
              // Re-open so the label shows the new skin at once.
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
      warn$('Could not queue the assistant option $animation: $error');
    }
  }
}