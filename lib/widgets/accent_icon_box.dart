import 'package:badges/badges.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../utils/color_contrast.dart';

/// A square icon container filled with the theme accent color (or a custom
/// [backgroundColor]) whose icon foreground color is automatically chosen for
/// optimal contrast.
class AccentIconBox extends StatelessWidget {
  final IconData icon;
  final Color? backgroundColor;
  final double size;
  final double iconSize;
  final BorderRadius? borderRadius;
  final Widget? badgeContent;
  final Color? badgeColor;

  const AccentIconBox({
    super.key,
    required this.icon,
    this.backgroundColor,
    this.size = 36,
    this.iconSize = 26,
    this.borderRadius,
    this.badgeContent,
    this.badgeColor,
  });

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final Color effectiveBg = backgroundColor ?? theme.accentColor;
    final Color effectiveFg = backgroundColor == null
        ? theme.activeColor
        : contrastColorFor(effectiveBg);

    final Widget box = Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        color: effectiveBg,
        borderRadius: borderRadius ?? BorderRadius.circular(2),
      ),
      child: Icon(icon, color: effectiveFg, size: iconSize),
    );

    if (badgeContent == null) {
      return box;
    }

    final Color effectiveBadgeColor = badgeColor ?? Colors.red;
    return Badge(
      badgeContent: IconTheme.merge(
        data: IconThemeData(color: contrastColorFor(effectiveBadgeColor)),
        child: badgeContent!,
      ),
      badgeStyle: BadgeStyle(
        padding: const EdgeInsets.all(1),
        badgeColor: effectiveBadgeColor,
      ),
      position: BadgePosition.bottomEnd(bottom: -6, end: -6),
      child: box,
    );
  }
}
