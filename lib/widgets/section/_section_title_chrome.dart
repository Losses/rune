import 'package:fluent_ui/fluent_ui.dart';

/// Internal hover, tap, opacity, and semantics wrapper shared by section
/// containers so hover state changes only rebuild the title chrome.
class SectionTitleChrome extends StatefulWidget {
  const SectionTitleChrome({
    super.key,
    required this.semanticLabel,
    required this.titleOpacity,
    required this.hoverOpacity,
    required this.child,
    this.onTap,
  });

  final String semanticLabel;
  final VoidCallback? onTap;
  final double titleOpacity;
  final double hoverOpacity;
  final Widget child;

  @override
  State<SectionTitleChrome> createState() => _SectionTitleChromeState();
}

class _SectionTitleChromeState extends State<SectionTitleChrome> {
  bool _isHovered = false;
  bool _isFocused = false;

  @override
  void didUpdateWidget(covariant SectionTitleChrome oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.onTap == null && (_isHovered || _isFocused)) {
      _isHovered = false;
      _isFocused = false;
    }
  }

  void _setHovered(bool hovered) {
    if (_isHovered == hovered) return;
    setState(() {
      _isHovered = hovered;
    });
  }

  void _setFocused(bool focused) {
    if (_isFocused == focused) return;
    setState(() {
      _isFocused = focused;
    });
  }

  @override
  Widget build(BuildContext context) {
    if (widget.onTap != null) {
      final isHighlighted = _isHovered || _isFocused;
      return FocusableActionDetector(
        mouseCursor: SystemMouseCursors.click,
        onShowHoverHighlight: _setHovered,
        onShowFocusHighlight: _setFocused,
        actions: <Type, Action<Intent>>{
          ActivateIntent: CallbackAction<ActivateIntent>(
            onInvoke: (_) {
              widget.onTap?.call();
              return null;
            },
          ),
        },
        child: Semantics(
          header: true,
          button: true,
          label: widget.semanticLabel,
          onTap: widget.onTap,
          excludeSemantics: true,
          child: GestureDetector(
            behavior: HitTestBehavior.translucent,
            onTap: widget.onTap,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minWidth: 48, minHeight: 48),
              child: Align(
                alignment: AlignmentDirectional.topStart,
                widthFactor: 1.0,
                heightFactor: 1.0,
                child: AnimatedOpacity(
                  opacity: isHighlighted
                      ? widget.hoverOpacity
                      : widget.titleOpacity,
                  duration: const Duration(milliseconds: 100),
                  child: widget.child,
                ),
              ),
            ),
          ),
        ),
      );
    }

    return Semantics(
      header: true,
      label: widget.semanticLabel,
      excludeSemantics: true,
      child: IgnorePointer(
        child: Opacity(
          opacity: widget.titleOpacity,
          child: widget.child,
        ),
      ),
    );
  }
}
