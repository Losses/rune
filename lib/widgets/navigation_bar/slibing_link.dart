import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/navigation/navigation_item.dart';

import 'flip_text.dart';
import 'utils/activate_link_action.dart';

class SlibingLink extends StatefulWidget {
  final NavigationItem route;
  final bool isSelected;
  final int? delay;
  final VoidCallback onPressed;

  const SlibingLink({
    super.key,
    required this.route,
    required this.isSelected,
    required this.delay,
    required this.onPressed,
  });

  @override
  State<SlibingLink> createState() => _SlibingLinkState();
}

class _SlibingLinkState extends State<SlibingLink>
    with SingleTickerProviderStateMixin {
  static const int _fadeDurationMs = 220;

  AnimationController? _entryController;
  Animation<double>? _entryOpacity;
  bool _entryStarted = false;

  bool _isHovered = false;
  bool _isFocus = false;

  final FocusNode _focusNode = FocusNode(debugLabel: 'Slibing Link');

  @override
  void initState() {
    super.initState();
    final delay = widget.delay;
    if (delay != null) {
      final delayMs = delay < 0 ? 0 : delay;
      final totalMs = delayMs + _fadeDurationMs;
      _entryController = AnimationController(
        vsync: this,
        duration: Duration(milliseconds: totalMs),
      );
      _entryOpacity = _entryController!.drive(
        CurveTween(
          curve: delayMs > 0
              ? Interval(
                  delayMs / totalMs,
                  1.0,
                  curve: Curves.easeOut,
                )
              : Curves.easeOut,
        ),
      );
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_entryController != null && !_entryStarted) {
      _entryStarted = true;
      final disableAnimations =
          MediaQuery.maybeDisableAnimationsOf(context) ?? false;
      if (disableAnimations) {
        _entryController!.value = 1.0;
      } else {
        _entryController!.forward();
      }
    }
  }

  @override
  void dispose() {
    _entryController?.dispose();
    _focusNode.dispose();
    super.dispose();
  }

  void _handleFocusHighlight(bool value) {
    setState(() {
      _isFocus = value;
    });
  }

  void _handleHoveHighlight(bool value) {
    setState(() {
      _isHovered = value;
    });
  }

  void _onPressed() {
    if (comboBoxOpened) {
      return;
    }

    widget.onPressed();
  }

  @override
  Widget build(BuildContext context) {
    final childFlipKey = 'child:${widget.route.path}';

    final theme = FluentTheme.of(context);
    final contentColor = theme.brightness == Brightness.dark
        ? theme.accentColor.lighter
        : theme.accentColor.darker;

    final Widget content = Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: FlipText(
        key: Key(childFlipKey),
        flipKey: childFlipKey,
        text: widget.route.titleBuilder(context),
        scale: 1,
        color: _isFocus ? contentColor : null,
        glowColor: contentColor,
        glowRadius: _isFocus ? 10 : 0,
        alpha: widget.isSelected || _isFocus
            ? 255
            : _isHovered
                ? 200
                : 100,
      ),
    );

    final Widget animatedContent = _entryOpacity != null
        ? FadeTransition(
            key: Key('animation-$childFlipKey'),
            opacity: _entryOpacity!,
            child: content,
          )
        : content;

    return Padding(
      padding: const EdgeInsets.only(right: 14),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: _onPressed,
        child: FocusableActionDetector(
          focusNode: _focusNode,
          onShowFocusHighlight: _handleFocusHighlight,
          onShowHoverHighlight: _handleHoveHighlight,
          actions: {
            ActivateIntent: ActivateLinkAction(context, _onPressed),
          },
          child: animatedContent,
        ),
      ),
    );
  }
}
