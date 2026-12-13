import 'package:fluent_ui/fluent_ui.dart';

/// Reveals [child] by scaling and fading it in once [revealed] becomes true
/// (when externally synchronized) or once [delay] has passed.
///
/// Until revealed, [child] is invisible and ignores pointers so taps cannot
/// reach hidden controls.
class ScaleFadeContainer extends StatefulWidget {
  final Widget child;
  final Duration delay;
  final Duration duration;

  /// When non-null, controls the reveal externally (for example, from the
  /// branding timeline) instead of scheduling an independent [delay] timer.
  final bool? revealed;

  const ScaleFadeContainer({
    super.key,
    required this.child,
    this.delay = const Duration(seconds: 0),
    this.duration = const Duration(milliseconds: 500),
    this.revealed,
  });

  @override
  ScaleFadeContainerState createState() => ScaleFadeContainerState();
}

class ScaleFadeContainerState extends State<ScaleFadeContainer>
    with SingleTickerProviderStateMixin {
  late AnimationController _controller;
  late Animation<double> _scaleAnimation;
  late Animation<double> _fadeAnimation;
  late bool _ignoringPointers;

  @override
  void initState() {
    super.initState();

    _controller = AnimationController(
      vsync: this,
      duration: widget.duration,
    );

    _scaleAnimation = Tween<double>(begin: 1.25, end: 1.0).animate(
      CurvedAnimation(
        parent: _controller,
        curve: Curves.easeOut,
      ),
    );

    _fadeAnimation = Tween<double>(begin: 0.0, end: 1.0).animate(
      CurvedAnimation(
        parent: _controller,
        curve: Curves.easeOut,
      ),
    );

    if (widget.revealed != null) {
      _ignoringPointers = !widget.revealed!;
      if (widget.revealed!) {
        _controller.forward();
      }
    } else {
      // A zero delay starts revealed so the first frame is already interactive.
      _ignoringPointers = widget.delay > Duration.zero;
      if (_ignoringPointers) {
        Future.delayed(widget.delay, _reveal);
      } else {
        _controller.forward();
      }
    }
  }

  @override
  void didUpdateWidget(covariant ScaleFadeContainer oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.revealed == true && oldWidget.revealed != true) {
      _reveal();
    }
  }

  void _reveal() {
    if (!mounted) return;
    if (_ignoringPointers) {
      setState(() => _ignoringPointers = false);
    }
    if (_controller.status == AnimationStatus.dismissed) {
      _controller.forward();
    }
  }

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _controller,
      builder: (context, child) {
        return Transform.scale(
          scale: _scaleAnimation.value,
          child: Opacity(
            opacity: _fadeAnimation.value,
            child: IgnorePointer(ignoring: _ignoringPointers, child: child),
          ),
        );
      },
      child: widget.child,
    );
  }
}
