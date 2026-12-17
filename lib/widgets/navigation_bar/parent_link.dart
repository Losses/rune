import 'package:flutter/foundation.dart';
import 'package:fluent_ui/fluent_ui.dart';

import 'flip_text.dart';
import 'utils/activate_link_action.dart';

class ParentLink extends StatefulWidget {
  final String titleFlipKey;
  final String text;
  final VoidCallback onPressed;

  const ParentLink({
    super.key,
    required this.titleFlipKey,
    required this.text,
    required this.onPressed,
  });

  @override
  ParentLinkState createState() => ParentLinkState();
}

class ParentLinkState extends State<ParentLink> {
  double _alpha = 80;
  bool _isFocus = false;
  double? _cachedScaledWidth;
  String? _cachedText;
  TextScaler? _cachedTextScaler;
  String? _cachedFontFamily;
  List<String>? _cachedFontFamilyFallback;

  final FocusNode _focusNode = FocusNode(debugLabel: 'Parent Link');

  @override
  void dispose() {
    super.dispose();
    _focusNode.dispose();
  }

  void _handleFocusHighlight(bool value) {
    setState(() {
      _isFocus = value;
    });
  }

  void _handleHoverHighlight(bool value) {
    setState(() {
      _alpha = value ? 100 : 80;
    });
  }

  double _getScaledWidth(BuildContext context, TextScaler textScaler) {
    final baseStyle = DefaultTextStyle.of(context).style;
    final themeBody = FluentTheme.of(context).typography.body;
    final fontFamily = baseStyle.fontFamily ?? themeBody?.fontFamily;
    final fontFamilyFallback =
        baseStyle.fontFamilyFallback ?? themeBody?.fontFamilyFallback;

    if (_cachedScaledWidth == null ||
        _cachedText != widget.text ||
        _cachedTextScaler != textScaler ||
        _cachedFontFamily != fontFamily ||
        !listEquals(_cachedFontFamilyFallback, fontFamilyFallback)) {
      final textPainter = TextPainter(
        text: TextSpan(
          text: widget.text,
          style: baseStyle.copyWith(
            fontFamily: fontFamily,
            fontFamilyFallback: fontFamilyFallback,
            fontSize: 17,
            fontVariations: const <FontVariation>[FontVariation('wght', 400)],
          ),
        ),
        textDirection: TextDirection.ltr,
        textScaler: textScaler,
      );
      textPainter.layout();

      _cachedScaledWidth = (textPainter.width * 5) + 12;
      textPainter.dispose();
      _cachedText = widget.text;
      _cachedTextScaler = textScaler;
      _cachedFontFamily = fontFamily;
      _cachedFontFamilyFallback = fontFamilyFallback == null
          ? null
          : List<String>.unmodifiable(fontFamilyFallback);
    }

    return _cachedScaledWidth!;
  }

  void _onPressed() {
    if (comboBoxOpened) {
      return;
    }

    widget.onPressed();
  }

  @override
  Widget build(BuildContext context) {
    final accentColor = FluentTheme.of(context).accentColor;

    return Container(
      constraints: BoxConstraints.tightFor(
        width: _getScaledWidth(context, MediaQuery.textScalerOf(context)),
      ),
      padding: const EdgeInsets.only(right: 12),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: _onPressed,
        child: FocusableActionDetector(
          focusNode: _focusNode,
          onShowFocusHighlight: _handleFocusHighlight,
          onShowHoverHighlight: _handleHoverHighlight,
          actions: {ActivateIntent: ActivateLinkAction(context, _onPressed)},
          child: Semantics(
            button: true,
            header: true,
            // Keep the 5× title's leading out of the sibling links, including
            // with tall CJK fonts. FlipText uses this style for its flight too.
            child: DefaultTextStyle.merge(
              style: const TextStyle(
                height: 1,
                leadingDistribution: TextLeadingDistribution.even,
              ),
              child: SizedBox(
                height: 80,
                child: FlipText(
                  key: Key(widget.titleFlipKey),
                  flipKey: widget.titleFlipKey,
                  text: widget.text,
                  // The 5× transform would paint a second line over the
                  // links and the page on a very narrow Zune layout.
                  maxLines: 1,
                  scale: 5,
                  alpha: _isFocus
                      ? 255
                      : MediaQuery.highContrastOf(context)
                      ? 185
                      : _alpha,
                  color: _isFocus ? accentColor : null,
                  glowColor: accentColor,
                  glowRadius: _isFocus ? 10 : 0,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
