import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/l10n.dart';
import '../../../widgets/title_bar/title_bar_metrics.dart';

/// A History picker uses Rune's canonical [ContentDialog] with a native title,
/// scrollable body, single vertical reading order, and a Cancel action.
class HistoryPicker extends StatelessWidget {
  const HistoryPicker({
    super.key,
    required this.title,
    required this.onClose,
    required this.child,
    this.maxWidth = 420,
    this.subtitle,
    this.primaryAction,
    this.dismissLabel,
  });

  final String title;
  final VoidCallback onClose;
  final Widget child;
  final double maxWidth;
  final Widget? subtitle;
  final Widget? primaryAction;
  final String? dismissLabel;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact =
            constraints.maxWidth < 260 || constraints.maxHeight < 220;
        return ContentDialog(
          constraints: BoxConstraints(maxWidth: maxWidth),
          style: compact
              ? const ContentDialogThemeData(
                  padding: EdgeInsets.all(8),
                  bodyPadding: EdgeInsets.all(8),
                )
              : null,
          title: Semantics(
            header: true,
            namesRoute: true,
            child: subtitle == null
                ? Text(title)
                : Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        title,
                        style: FluentTheme.of(context).typography.subtitle,
                      ),
                      const SizedBox(height: 4),
                      subtitle!,
                    ],
                  ),
          ),
          content: MetaData(
            metaData: ModalDragHitRegion.content,
            child: FocusTraversalGroup(
              policy: OrderedTraversalPolicy(),
              child: SingleChildScrollView(child: child),
            ),
          ),
          actions: [
            ?primaryAction,
            Button(
              onPressed: onClose,
              child: Text(dismissLabel ?? s.cancel),
            ),
          ],
        );
      },
    );
  }
}

/// Compact Fluent jump button displaying a label and optional play count on
/// separate lines, using [FilledButton] when selected.
class HistoryJumpTile extends StatelessWidget {
  const HistoryJumpTile({
    super.key,
    required this.title,
    required this.selected,
    required this.onPressed,
    this.plays,
    this.fullLabel,
    this.focusNode,
  });

  final String title;
  final String? fullLabel;
  final int? plays;
  final bool selected;
  final VoidCallback? onPressed;
  final FocusNode? focusNode;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final theme = FluentTheme.of(context);
    final enabled = onPressed != null;
    final semanticsLabel = [
      fullLabel ?? title,
      if (plays case final count?) s.historyPlaysCount(count),
      if (!enabled && plays == null) s.historySilent,
    ].join(', ');
    final body = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          title,
          style: (theme.typography.bodyStrong ?? const TextStyle()).copyWith(
            fontFeatures: const [FontFeature.tabularFigures()],
          ),
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
        ),
        if (plays case final count?)
          Text(
            count == 0 ? s.historySilent : s.historyPlaysCount(count),
            style: (theme.typography.caption ?? const TextStyle()).copyWith(
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
      ],
    );
    final button = selected
        ? FilledButton(
            focusNode: focusNode,
            onPressed: onPressed,
            style: const ButtonStyle(
              padding: WidgetStatePropertyAll(
                EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              ),
            ),
            child: body,
          )
        : Button(
            focusNode: focusNode,
            onPressed: onPressed,
            style: const ButtonStyle(
              padding: WidgetStatePropertyAll(
                EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              ),
            ),
            child: body,
          );
    return Semantics(
      button: true,
      enabled: enabled,
      selected: selected,
      excludeSemantics: true,
      label: semanticsLabel,
      child: Tooltip(
        message: semanticsLabel,
        child: button,
      ),
    );
  }
}
