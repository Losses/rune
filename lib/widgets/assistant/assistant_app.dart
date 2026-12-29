import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart' show FluentTheme;
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show kMiddleMouseButton;
import 'package:flutter/widgets.dart';
import 'package:provider/provider.dart';

import '../../config/theme.dart';
import '../../l10n/app_localizations.dart';
import '../../utils/character.dart';
import '../../utils/l10n.dart';
import '../../utils/rune_log.dart';
import '../ax_reveal/widgets/reveal_effect_context.dart';
import 'assistant_bounds.dart';
import 'assistant_bubble.dart';
import 'assistant_cast.dart';
import 'assistant_figure.dart';
import 'assistant_playback.dart';

/// The widget tree rendered into the assistant window: the character drawn from the
/// poses its clock produces, with its bubble opening above it, on a window that
/// stays transparent around them.
///
/// The character answers the pointer: a click toggles the now-playing card, the
/// middle button opens the options, and a drag moves the window (through
/// [onDrag]). The bubble's media card reads [playback], the snapshot stream the
/// main process forwards, so the assistant shows the same track as the main
/// window without a Rust hub of its own.
class AssistantApp extends StatefulWidget {
  final Character character;
  final AssistantBubbleController bubble;
  final AssistantPlaybackModel playback;

  /// How the character looks. The window has room above its box for the bubble.
  final AssistantFigure figure;
  final Locale locale;

  /// The brightness the main window resolved, overriding the platform's own.
  final Brightness? brightness;

  /// Move the window by a pointer delta, in logical pixels.
  final void Function(Offset delta) onDrag;

  /// A pan won the gesture arena: a drag begins (before the first [onDrag]).
  final VoidCallback onDragStart;

  /// The pan ended or was cancelled.
  final VoidCallback onDragEnd;

  /// Whether the assistant announces track changes, for the options checkbox.
  final bool Function() announceEnabled;
  final void Function(bool value) onAnnounceChanged;

  /// The looks the character has, the one it has on, and the write-back for the skin option.
  final List<AssistantSkin> skins;
  final ValueListenable<AssistantSkin> skin;
  final void Function(String name) onSkinChanged;

  const AssistantApp({
    super.key,
    required this.character,
    required this.bubble,
    required this.playback,
    required this.figure,
    required this.locale,
    this.brightness,
    required this.onDrag,
    required this.onDragStart,
    required this.onDragEnd,
    required this.announceEnabled,
    required this.onAnnounceChanged,
    required this.skins,
    required this.skin,
    required this.onSkinChanged,
  });

  @override
  State<AssistantApp> createState() => _AssistantAppState();
}

class _AssistantAppState extends State<AssistantApp> {
  /// How often the dance option was chosen.
  int _dances = 0;

  void _onCharacterDown(PointerDownEvent event, BuildContext context) {
    if (event.buttons == kMiddleMouseButton) {
      _showOptions(context);
    }
  }

  void _onCharacterTap() {
    final playback = widget.playback;
    widget.bubble.toggle(
      AssistantMediaBubble(
        onPlayPause: playback.onPlayPause,
        onPrevious: playback.onPrevious,
        onNext: playback.onNext,
        onMode: playback.onMode,
      ),
    );
  }

  void _onPanUpdate(DragUpdateDetails details) {
    widget.onDrag(details.delta);
  }

  @override
  Widget build(BuildContext context) {
    return ChangeNotifierProvider.value(
      value: widget.playback,
      child: Localizations(
        locale: widget.locale,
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
                  widget.brightness ??
                      WidgetsBinding
                          .instance
                          .platformDispatcher
                          .platformBrightness,
                ),
                child: RevealEffectContext(
                  child: ListenableBuilder(
                    listenable: widget.bubble,
                    builder: (context, _) {
                      final content = widget.bubble.content;
                      final layout = assistantWindowLayout(
                        characterSize: widget.figure.boxSize,
                        bubbleSize: content?.boxSize,
                        headInBox: widget.figure.headInBox,
                      );
                      return Stack(
                        children: [
                          Positioned.fromRect(
                            rect: layout.characterBox,
                            child: GestureDetector(
                              behavior: HitTestBehavior.opaque,
                              onTap: _onCharacterTap,
                              onPanStart: (_) => widget.onDragStart(),
                              onPanUpdate: _onPanUpdate,
                              onPanEnd: (_) => widget.onDragEnd(),
                              onPanCancel: widget.onDragEnd,
                              child: Listener(
                                onPointerDown: (event) =>
                                    _onCharacterDown(event, context),
                                child: widget.figure.view(
                                  widget.character,
                                  widget.skin,
                                ),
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
                                onDismiss: widget.bubble.hide,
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
    widget.bubble.show(
      AssistantOptionsBubble(
        prompt: s.assistantOptionsPrompt,
        options: [
          AssistantOption(
            label: s.assistantOptionDance,
            onChanged: (_) => _dance(),
          ),
          AssistantOption(label: s.assistantOptionNap, onChanged: (_) => _play('Sleep')),
          AssistantOption(
            label: s.assistantOptionAnnounce,
            checkbox: true,
            selected: widget.announceEnabled(),
            onChanged: (value) {
              widget.onAnnounceChanged(value);
              // Re-open so the checkbox shows the new state at once.
              _showOptions(context);
            },
          ),
          AssistantOption(
            label: s.assistantOptionSkin(widget.skin.value.name),
            onChanged: (_) {
              final skins = widget.skins;
              final at = skins.indexWhere((entry) => entry.name == widget.skin.value.name);
              final next = skins[(at + 1) % skins.length];
              widget.onSkinChanged(next.name);
            },
          ),
        ],
      ),
    );
  }

  void _dance() {
    final dances = widget.figure.dances;
    _play(dances[_dances++ % dances.length]);
  }

  void _play(String animation) {
    unawaited(_playAsync(animation));
  }

  Future<void> _playAsync(String animation) async {
    try {
      await widget.character.play(animation);
    } on Object catch (error) {
      warn$('Could not queue the assistant option $animation: $error');
    }
  }
}