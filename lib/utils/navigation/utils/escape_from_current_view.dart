import '../../../widgets/directional_input/directional_auto_hide.dart';

import 'escape_from_cover_art_wall.dart';
import 'escape_from_lyrics.dart';
import 'escape_from_search.dart';
import 'escape_from_visualizer_lab.dart';

/// Leaves what is shown in place of a library page: the visualizer lab, the
/// search, the lyrics or the cover wall, in that order. Returns whether there
/// was one of them to leave.
///
/// With a remote, the controls shown over the visualizer hide first, and the
/// next call leaves the page.
bool escapeFromCurrentView() {
  if (escapeFromVisualizerLab()) return true;
  if (DirectionalAutoHideScope.hide()) return true;
  if (escapeFromSearch()) return true;
  if (escapeFromLyrics()) return true;
  if (escapeFromCoverArtWall()) return true;
  return false;
}
