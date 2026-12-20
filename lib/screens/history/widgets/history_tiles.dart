import 'package:fluent_ui/fluent_ui.dart';

import '../../../bindings/bindings.dart';
import '../../../utils/gradient.dart';
import '../../../widgets/tile/tile.dart';
import '../collection/history_artwork.dart';
import 'history_interaction.dart';

/// A square artwork tile built on [HistoryAction] with `reveal: true`,
/// inheriting Rune's [TileFrame] border, [Tile.defaultRadius], reveal wash,
/// and pressure response.
class HistoryMediaTile extends StatelessWidget {
  const HistoryMediaTile({
    super.key,
    required this.label,
    required this.onPressed,
    required this.title,
    this.artist,
    this.album,
    this.coverArtUuid,
    this.entityKey,
    this.kind,
    this.size,
    this.tooltip,
    this.focusNode,
    this.selected,
    this.showScrim = false,
    this.scrimHeight = 80,
    this.badge,
    this.caption,
    this.captionExpanded = false,
  });

  final String label;
  final VoidCallback onPressed;
  final String title;
  final String? artist;
  final String? album;
  final String? coverArtUuid;
  final String? entityKey;
  final HistoryEntityKindSignal? kind;
  final double? size;
  final String? tooltip;
  final FocusNode? focusNode;
  final bool? selected;
  final bool showScrim;
  final double scrimHeight;
  final Widget? badge;
  final Widget? caption;
  final bool captionExpanded;

  @override
  Widget build(BuildContext context) {
    final stack = Stack(
      fit: StackFit.expand,
      children: [
        HistoryArtwork(
          title: title,
          artist: artist,
          album: album,
          coverArtUuid: coverArtUuid,
          entityKey: entityKey,
          kind: kind,
          size: size,
        ),
        if (showScrim)
          Align(
            alignment: Alignment.bottomCenter,
            child: Container(
              height: scrimHeight,
              decoration: BoxDecoration(
                gradient: fadeGradient(Colors.black.withAlpha(160)),
              ),
            ),
          ),
        if (badge != null)
          PositionedDirectional(top: 0, start: 0, child: badge!),
        if (caption != null)
          PositionedDirectional(
            start: 0,
            end: captionExpanded ? 0 : null,
            bottom: 0,
            child: caption!,
          ),
      ],
    );
    return HistoryAction(
      label: label,
      tooltip: tooltip,
      focusNode: focusNode,
      selected: selected,
      reveal: true,
      onPressed: onPressed,
      child: size != null
          ? SizedBox.square(dimension: size, child: stack)
          : AspectRatio(aspectRatio: 1, child: stack),
    );
  }
}

/// A solid-fill tile framed by Rune's [TileFrame] and [Tile.defaultRadius].
///
/// Interactive instances (when [onPressed] is non-null) delegate to
/// [HistoryAction] with `reveal: true`. Non-interactive instances render a
/// bare [TileFrame] with optional [Tooltip] and [Semantics].
class HistoryStatTile extends StatelessWidget {
  const HistoryStatTile({
    super.key,
    required this.fillColor,
    required this.child,
    this.minHeight,
    this.size,
    this.padding = const EdgeInsets.all(8),
    this.alignment,
    this.onPressed,
    this.label,
    this.tooltip,
    this.focusNode,
    this.selected,
  });

  final Color fillColor;
  final Widget child;
  final double? minHeight;
  final double? size;
  final EdgeInsetsGeometry padding;
  final AlignmentGeometry? alignment;
  final VoidCallback? onPressed;
  final String? label;
  final String? tooltip;
  final FocusNode? focusNode;
  final bool? selected;

  @override
  Widget build(BuildContext context) {
    final content = Container(
      width: size,
      height: size,
      constraints: minHeight != null
          ? BoxConstraints(minHeight: minHeight!)
          : null,
      color: fillColor,
      padding: padding,
      alignment: alignment,
      child: child,
    );
    if (onPressed != null) {
      return HistoryAction(
        label: label ?? '',
        tooltip: tooltip,
        focusNode: focusNode,
        selected: selected,
        reveal: true,
        onPressed: onPressed!,
        child: content,
      );
    }
    Widget framed = TileFrame(
      radius: Tile.defaultRadius,
      expand: false,
      child: content,
    );
    if (tooltip != null) {
      framed = Tooltip(message: tooltip!, child: framed);
    }
    if (label != null) {
      framed = Semantics(
        label: label,
        selected: selected,
        excludeSemantics: true,
        child: framed,
      );
    }
    return framed;
  }
}
