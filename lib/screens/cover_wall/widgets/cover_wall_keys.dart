import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/platform.dart';

/// The keys of the cover wall page with a keyboard: while the visualizer
/// shows, right and left go to the next and the previous scene, and R to a
/// random one. The page holds the focus for them, and a click gives it back.
///
/// With a remote it is [child] itself. Left and right move the focus between
/// the controls there, and nothing that cannot be seen takes the focus: the
/// scenes are chosen from a button among the controls.
class CoverWallKeys extends StatefulWidget {
  const CoverWallKeys({
    super.key,
    required this.showVisualizer,
    required this.onNext,
    required this.onPrevious,
    required this.onRandom,
    required this.child,
  });

  /// Whether the page runs the visualizer, which the keys are for.
  final bool showVisualizer;

  /// Goes to the next scene.
  final VoidCallback onNext;

  /// Goes to the previous scene.
  final VoidCallback onPrevious;

  /// Goes to a random scene.
  final VoidCallback onRandom;

  /// The page.
  final Widget child;

  @override
  State<CoverWallKeys> createState() => _CoverWallKeysState();
}

class _CoverWallKeysState extends State<CoverWallKeys> {
  final _focusNode = FocusNode();

  @override
  void dispose() {
    _focusNode.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (usesDirectionalInput) return widget.child;
    // The page needs the focus for the keys; a click takes it back.
    return CallbackShortcuts(
      bindings: {
        if (widget.showVisualizer) ...{
          const SingleActivator(LogicalKeyboardKey.arrowRight): widget.onNext,
          const SingleActivator(LogicalKeyboardKey.arrowLeft):
              widget.onPrevious,
          const SingleActivator(LogicalKeyboardKey.keyR): widget.onRandom,
        },
      },
      child: Focus(
        autofocus: widget.showVisualizer,
        focusNode: _focusNode,
        child: Listener(
          onPointerDown: (_) => _focusNode.requestFocus(),
          child: widget.child,
        ),
      ),
    );
  }
}
