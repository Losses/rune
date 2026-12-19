import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/navigation/navigation_item.dart';
import '../../utils/platform.dart';
import '../directional_input/directional_focus.dart';

import 'flip_text.dart';
import 'utils/activate_link_action.dart';

class SlibingLink extends StatefulWidget {
  final NavigationItem route;
  final bool isSelected;
  final int? delay;
  final VoidCallback onPressed;
  final double bottomPadding;

  const SlibingLink({
    super.key,
    required this.route,
    required this.isSelected,
    required this.delay,
    required this.onPressed,
    this.bottomPadding = 12,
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
              ? Interval(delayMs / totalMs, 1.0, curve: Curves.easeOut)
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

    // This is actionable, 17px text. Retain the quieter inactive state
    // without fading it below 4.5:1 on Rune's light and dark backgrounds.
    final inactiveAlpha = MediaQuery.highContrastOf(context)
        ? 185.0
        : theme.brightness == Brightness.dark
        ? 128.0
        : 153.0;
    final Widget content = Padding(
      padding: EdgeInsets.only(bottom: widget.bottomPadding, right: 14),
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
            : inactiveAlpha,
      ),
    );

    final Widget animatedContent = _entryOpacity != null
        ? FadeTransition(
            key: Key('animation-$childFlipKey'),
            opacity: _entryOpacity!,
            child: content,
          )
        : content;

    final Widget link = FocusableActionDetector(
      focusNode: _focusNode,
      onShowFocusHighlight: _handleFocusHighlight,
      onShowHoverHighlight: _handleHoveHighlight,
      actions: {ActivateIntent: ActivateLinkAction(context, _onPressed)},
      child: ConstrainedBox(
        constraints: const BoxConstraints(minWidth: 48, minHeight: 48),
        child: Align(
          alignment: Alignment.topLeft,
          widthFactor: 1,
          heightFactor: 1,
          child: animatedContent,
        ),
      ),
    );

    return Semantics(
      button: true,
      selected: widget.isSelected,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: _onPressed,
        // With a remote, Back on a page at the top of the library moves the
        // focus to the link of the page that is shown.
        child: usesDirectionalInput
            ? DirectionalInitialFocus(enabled: widget.isSelected, child: link)
            : link,
      ),
    );
  }
}
