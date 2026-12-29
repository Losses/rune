import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../../bindings/bindings.dart' show CharacterFrameSignal;
import '../../utils/character.dart';
import 'assistant_bellamy.dart';
import 'assistant_bounds.dart';
import 'assistant_cast.dart';
import 'assistant_hand_worker.dart';
import 'assistant_hawkin.dart';
import 'assistant_renderer.dart';

/// How a character appears in the assistant window: its box, where its head is,
/// the view that draws it and the shape that takes the pointer. The window, its
/// bubble and its drags are the same for all characters.
abstract class AssistantFigure {
  /// The figure of [character].
  factory AssistantFigure.of(
    AssistantCharacter character, {
    HandDancer Function()? createHand,
  }) => character.dancesByItself
      ? HawkinFigure(createEngine: createHand)
      : BellamyFigure();

  /// The character's box, in logical pixels.
  Size get boxSize;

  /// The animations the dance option plays, in turn.
  List<String> get dances;

  /// What it does when the playing track becomes a favorite, if anything.
  String? get thanks;

  /// The point of the character in [box] that the bubble's tail aims at.
  Offset headInBox(Rect box);

  /// The part of [box] that [inputRuns] is measured in.
  Rect canvasInBox(Rect box);

  /// The character's silhouette in [canvas]-local logical pixels.
  Future<List<Rect>> inputRuns(CharacterFrameSignal frame, Rect canvas);

  /// The widget that draws the character.
  Widget view(Character character, ValueListenable<AssistantSkin> skin);

  /// Put on another look. Only characters that draw themselves use it: the sheep's
  /// view listens to its skin.
  void wear(AssistantSkin skin);

  /// Forward a signal of the music that was heard [age] seconds ago. Only characters that dance in their own
  /// process use it.
  void hear(Float32List signal, {double age = 0});

  void dispose();
}

/// The sheep, drawn by a shader from the poses of its runtime.
class BellamyFigure implements AssistantFigure {
  @override
  Size get boxSize => kAssistantWindowSize;

  @override
  List<String> get dances => const ['Bounce'];

  @override
  String? get thanks => null;

  @override
  Offset headInBox(Rect box) => bellamyHeadInBox(box);

  @override
  Rect canvasInBox(Rect box) => bellamyCanvasInBox(box);

  @override
  Future<List<Rect>> inputRuns(CharacterFrameSignal frame, Rect canvas) =>
      bellamySheepInputRects(
        Float32List.fromList(frame.blocks),
        canvas,
        mirrored: frame.facing > 0,
      );

  @override
  Widget view(Character character, ValueListenable<AssistantSkin> skin) =>
      AssistantCharacterView(character: character, skin: skin);

  @override
  void wear(AssistantSkin skin) {}

  @override
  void hear(Float32List signal, {double age = 0}) {}

  @override
  void dispose() {}
}
