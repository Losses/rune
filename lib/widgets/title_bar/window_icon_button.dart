import 'package:fluent_ui/fluent_ui.dart';

class WindowIconButton extends StatefulWidget {
  final VoidCallback onPressed;
  final Widget? child;
  final Color? hoverColor;
  final Color? pressedColor;
  final Color? hoverIconColor;
  final Color? pressedIconColor;

  const WindowIconButton({
    super.key,
    required this.onPressed,
    this.child,
    this.hoverColor,
    this.pressedColor,
    this.hoverIconColor,
    this.pressedIconColor,
  });

  @override
  State<WindowIconButton> createState() => _WindowIconButtonState();
}

class _WindowIconButtonState extends State<WindowIconButton> {
  bool isHovered = false;
  bool isPressed = false;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    final Color backgroundColor;
    final Color? iconColor;
    if (isPressed && isHovered) {
      backgroundColor =
          widget.pressedColor ??
          widget.hoverColor ??
          theme.resources.textFillColorPrimary.withValues(alpha: 0.12);
      iconColor = widget.pressedIconColor ?? widget.hoverIconColor;
    } else if (isHovered) {
      backgroundColor =
          widget.hoverColor ??
          theme.resources.textFillColorPrimary.withValues(alpha: 0.08);
      iconColor = widget.hoverIconColor;
    } else {
      backgroundColor = Colors.transparent;
      iconColor = null;
    }

    final child = iconColor != null && widget.child != null
        ? IconTheme.merge(
            data: IconThemeData(color: iconColor),
            child: widget.child!,
          )
        : widget.child;

    return MouseRegion(
      onEnter: (_) => setState(() => isHovered = true),
      onExit: (_) => setState(() {
        isHovered = false;
        isPressed = false;
      }),
      child: Listener(
        onPointerDown: (_) => setState(() => isPressed = true),
        onPointerUp: (_) {
          final shouldTrigger = isPressed;
          setState(() => isPressed = false);
          if (shouldTrigger) {
            widget.onPressed();
          }
        },
        onPointerCancel: (_) => setState(() => isPressed = false),
        child: Container(
          width: 46,
          height: 30,
          decoration: BoxDecoration(color: backgroundColor),
          child: child,
        ),
      ),
    );
  }
}
