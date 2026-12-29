import '../../constants/configurations.dart';
import 'assistant_bellamy.dart';
import 'assistant_hawkin.dart';

/// One look of a character.
class AssistantSkin {
  final String name;
  final int id;

  const AssistantSkin({required this.name, required this.id});
}

/// A character the assistant can draw and what both processes and the settings
/// page know about it. How it is drawn is its figure's (`assistant_figure.dart`).
class AssistantCharacter {
  /// Its name, which is also the name of its catalog in `visualizer/characters/`.
  final String name;

  /// Its looks. The first one is the default.
  final List<AssistantSkin> skins;

  /// The setting that keeps the name of the chosen look.
  final String skinKey;

  /// Whether it hears the music in the assistant process and picks its own moves.
  final bool dancesByItself;

  const AssistantCharacter({
    required this.name,
    required this.skins,
    required this.skinKey,
    required this.dancesByItself,
  });

  /// The look called [name], or the default for an unknown or unset one.
  AssistantSkin skinNamed(String? name) =>
      skins.firstWhere((skin) => skin.name == name, orElse: () => skins.first);
}

const AssistantCharacter kBellamyCharacter = AssistantCharacter(
  name: kAssistantDefaultSkin,
  skins: kBellamySkins,
  skinKey: kAssistantSheepSkinKey,
  dancesByItself: false,
);

const AssistantCharacter kHawkinCharacter = AssistantCharacter(
  name: 'Hawkin',
  skins: kHawkinSkins,
  skinKey: kAssistantHandSkinKey,
  dancesByItself: true,
);

/// Everyone the settings page offers.
const List<AssistantCharacter> kAssistantCharacters = [
  kBellamyCharacter,
  kHawkinCharacter,
];

/// The character stored as [name], or the default when nothing is stored or an
/// older build stored one that no longer has a catalog.
AssistantCharacter assistantCharacterNamed(String? name) =>
    kAssistantCharacters.firstWhere(
      (character) => character.name == name,
      orElse: () => kBellamyCharacter,
    );
