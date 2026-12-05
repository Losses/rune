import 'package:fluent_ui/fluent_ui.dart';

/// Reveals [child] by scaling and fading it in once [delay] has passed.
///
/// Until then [child] is invisible but would still be hit-testable, so it
/// ignores pointers: taps must not reach controls the user cannot see. This
/// follows the reveal's own timer rather than any animation shown meanwhile, so
/// it lifts even if that animation never completes.
class ScaleFadeContainer extends StatefulWidget {
  final Widget child;
  final Duration delay;
  final Duration duration;

  const ScaleFadeContainer({
    super.key,
    required this.child,
    this.delay = const Duration(seconds: 0),
    this.duration = const Duration(milliseconds: 500),
  });

  @override
  ScaleFadeContainerState createState() => ScaleFadeContainerState();
}

class ScaleFadeContainerState extends State<ScaleFadeContainer>
    with SingleTickerProviderStateMixin {
  late AnimationController _controller;
  late Animation<double> _scaleAnimation;
  late Animation<double> _fadeAnimation;
  late bool _revealing;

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

    // A zero delay starts revealed so the first frame is already interactive.
    _revealing = widget.delay > Duration.zero;
    if (_revealing) {
      Future.delayed(widget.delay, _reveal);
    } else {
      _controller.forward();
    }
  }

  void _reveal() {
    if (!mounted) return;
    setState(() => _revealing = false);
    _controller.forward();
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
            child: IgnorePointer(ignoring: _revealing, child: widget.child),
          ),
        );
      },
    );
  }
}
