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

  @override
  void didUpdateWidget(covariant SectionTitleChrome oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.onTap == null && _isHovered) {
      _isHovered = false;
    }
  }

  void _setHovered(bool hovered) {
    if (_isHovered == hovered) return;
    setState(() {
      _isHovered = hovered;
    });
  }

  @override
  Widget build(BuildContext context) {
    // The title is not focusable, since its main purpose is for decoration.
    // Navigation entries should provide keyboard-accessible equivalents for
    // onTap on the same screen.
    if (widget.onTap != null) {
      return Semantics(
        header: true,
        button: true,
        label: widget.semanticLabel,
        onTap: widget.onTap,
        excludeSemantics: true,
        child: MouseRegion(
          cursor: SystemMouseCursors.click,
          onEnter: (_) => _setHovered(true),
          onExit: (_) => _setHovered(false),
          child: GestureDetector(
            behavior: HitTestBehavior.translucent,
            onTap: widget.onTap,
            child: AnimatedOpacity(
              opacity: _isHovered ? widget.hoverOpacity : widget.titleOpacity,
              duration: const Duration(milliseconds: 100),
              child: widget.child,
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
