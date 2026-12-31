import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../providers/visualizer_scenes.dart';

final _darkVariants = Expando<FluentThemeData>();

/// The dark variant of [theme], with its accent, density, font and cursor.
///
/// A theme always gets the same variant: theme data has no equality of its own,
/// so a new one would rebuild everything under it that reads the theme.
FluentThemeData darkVariantOf(FluentThemeData theme) =>
    _darkVariants[theme] ??= FluentThemeData(
      brightness: Brightness.dark,
      accentColor: theme.accentColor,
      visualDensity: theme.visualDensity,
      fontFamily: theme.typography.body?.fontFamily,
      cursorOpacityAnimates: theme.cursorOpacityAnimates,
    );

/// Scenes draw on black, so while a page shows one, [child] uses the
/// dark variant of the app theme even in light mode: dark overlays and light
/// text stay readable over the picture.
class VisualizerDarkTheme extends StatelessWidget {
  const VisualizerDarkTheme({
    super.key,
    required this.child,
    this.enabled = true,
  });

  final Widget child;

  /// Whether [child] is on a page that shows scenes at all.
  final bool enabled;

  @override
  Widget build(BuildContext context) {
    final sceneShowing = context.select<VisualizerScenesProvider, bool>(
      (p) => p.sceneShowing,
    );
    final theme = FluentTheme.of(context);
    final dark = enabled && sceneShowing && !theme.brightness.isDark;

    // Always under a theme of its own, so that switching to the dark one does
    // not rebuild [child] from scratch (which would restart the visualizer).
    return FluentTheme(data: dark ? darkVariantOf(theme) : theme, child: child);
  }
}
