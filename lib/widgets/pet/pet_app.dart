import 'package:flutter/widgets.dart';

import '../../utils/character.dart';
import 'pet_renderer.dart';

/// The widget tree rendered into the agent window: the character drawn from the
/// poses its clock produces, on a window that stays transparent around it.
class PetApp extends StatelessWidget {
  final Character character;

  const PetApp({super.key, required this.character});

  @override
  Widget build(BuildContext context) {
    return PetCharacterView(character: character);
  }
}