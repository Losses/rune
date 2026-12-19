import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';

import '../../widgets/navigation_bar/utils/activate_link_action.dart';

class TileFrame extends StatelessWidget {
  const TileFrame({
    super.key,
    required this.child,
    this.radius = Tile.defaultRadius,
    this.borderWidth,
    this.focused = false,
    this.hovered = false,
    this.expand = true,
  });

  final Widget child;
  final double radius;
  final double? borderWidth;
  final bool focused;
  final bool hovered;
  final bool expand;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    Color borderColor;
    List<BoxShadow>? boxShadow;
    double resolvedBorderWidth = borderWidth ?? 1;

    if (focused) {
      borderColor = theme.accentColor;
      boxShadow = [
        BoxShadow(
          color: theme.accentColor.withValues(alpha: 0.5),
          blurRadius: 10,
          spreadRadius: 2,
        ),
      ];
      resolvedBorderWidth *= 2;
    } else if (hovered) {
      borderColor = theme.resources.controlStrokeColorDefault;
    } else {
      borderColor = theme.resources.controlStrokeColorSecondary;
    }

    return AnimatedContainer(
      duration: theme.fastAnimationDuration,
      width: expand ? double.infinity : null,
      height: expand ? double.infinity : null,
      decoration: BoxDecoration(
        border: Border.all(
          color: borderColor,
          width: resolvedBorderWidth,
        ),
        borderRadius: BorderRadius.circular(radius),
        boxShadow: focused ? boxShadow : null,
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(radius - 1),
        child: child,
      ),
    );
  }
}

class Tile extends StatefulWidget {
  static const double defaultRadius = 4;

  const Tile({
    super.key,
    required this.onPressed,
    required this.child,
    this.radius = defaultRadius,
    this.borderWidth,
    this.tolerateMode = false,
  });

  final bool tolerateMode;
  final VoidCallback? onPressed;
  final Widget child;
  final double radius;
  final double? borderWidth;

  @override
  TileState createState() => TileState();
}

class TileState extends State<Tile> {
  bool _isHovered = false;
  bool _isFocused = false;

  Timer? _delayTimer;

  final FocusNode _focusNode = FocusNode(debugLabel: 'Tile');

  @override
  void dispose() {
    super.dispose();
    _focusNode.dispose();
  }

  void _handleFocusHighlight(bool value) {
    setState(() {
      _isFocused = value;
    });
  }

  void _handleHoverHighlight(bool value) {
    setState(() {
      _isHovered = value;
    });
  }

  void _handleDelayedPress() {
    if (widget.onPressed == null) return;

    // Cancel any existing timer
    _delayTimer?.cancel();

    _delayTimer = Timer(const Duration(milliseconds: 120), () {
      if (mounted) {
        widget.onPressed?.call();
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final child = FocusableActionDetector(
      focusNode: _focusNode,
      onShowFocusHighlight: _handleFocusHighlight,
      onShowHoverHighlight: _handleHoverHighlight,
      actions: {
        ActivateIntent: ActivateLinkAction(context, widget.onPressed),
      },
      child: TileFrame(
        radius: widget.radius,
        borderWidth: widget.borderWidth,
        focused: _isFocused,
        hovered: _isHovered,
        child: widget.child,
      ),
    );

    if (widget.tolerateMode) {
      return Listener(
        onPointerUp: (_) => _handleDelayedPress(),
        child: child,
      );
    }

    return GestureDetector(
      onTap: _handleDelayedPress,
      child: child,
    );
  }
}
