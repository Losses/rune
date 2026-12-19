import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/l10n.dart';
import '../../../widgets/title_bar/title_bar_metrics.dart';
import '../widgets/history_interaction.dart';
import '../widgets/history_metro.dart';

/// A History picker uses Rune's modal route with a single vertical reading
/// order, even at band widths where the regular dialog has a wider minimum.
class HistoryPicker extends StatelessWidget {
  const HistoryPicker({
    super.key,
    required this.title,
    required this.onClose,
    required this.child,
    this.maxWidth = 420,
  });

  final String title;
  final VoidCallback onClose;
  final Widget child;
  final double maxWidth;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final m = HistoryMetro.of(context);
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact =
            constraints.maxWidth < 260 || constraints.maxHeight < 220;
        return ContentDialog(
          constraints: BoxConstraints(maxWidth: maxWidth),
          style: const ContentDialogThemeData(
            padding: EdgeInsets.zero,
            bodyPadding: EdgeInsets.zero,
          ),
          content: MetaData(
            metaData: ModalDragHitRegion.content,
            child: FocusTraversalGroup(
              policy: OrderedTraversalPolicy(),
              child: SingleChildScrollView(
                padding: EdgeInsets.all(compact ? 6 : 24),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    LayoutBuilder(
                      builder: (context, header) {
                        final scaler = MediaQuery.textScalerOf(context);
                        // Short titles can share a row with Close even on a
                        // band. Prefer the smaller heading for a phone-sized
                        // date and let long translations wrap at full width.
                        final smallTitle =
                            compact ||
                            header.maxWidth < scaler.scale(28) * 10 + 56;
                        return OverflowBar(
                          spacing: 6,
                          alignment: MainAxisAlignment.spaceBetween,
                          overflowAlignment: OverflowBarAlignment.end,
                          children: [
                            Semantics(
                              header: true,
                              namesRoute: true,
                              child: Text(
                                title,
                                style: m.type(
                                  smallTitle ? 20 : 28,
                                  weight: FontWeight.w300,
                                  height: 1.1,
                                ),
                              ),
                            ),
                            HistoryAction(
                              label: s.close,
                              tooltip: s.close,
                              onPressed: onClose,
                              child: const SizedBox.square(
                                dimension: 50,
                                child: Center(
                                  child: Icon(Symbols.close, size: 22),
                                ),
                              ),
                            ),
                          ],
                        );
                      },
                    ),
                    SizedBox(height: compact ? 4 : 12),
                    child,
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}

/// Square-cornered jump tiles keep label and count on separate lines.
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
    final m = HistoryMetro.of(context);
    final enabled = onPressed != null;
    final background = selected
        ? m.accentFill
        : enabled
        ? m.tile
        : FluentTheme.of(context).resources.cardBackgroundFillColorSecondary;
    final foreground = selected
        ? historyOnColor(background)
        : enabled
        ? m.ink
        : m.muted;
    final label = [
      fullLabel ?? title,
      if (plays case final count?) s.historyPlaysCount(count),
      if (!enabled && plays == null) s.historySilent,
    ].join(', ');
    final tile = Container(
      constraints: BoxConstraints(minHeight: plays == null ? 50 : 84),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: background,
        border: Border.all(color: selected ? m.accent : m.hairline),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            title,
            style: m.type(
              20,
              weight: FontWeight.w300,
              height: 1.1,
              color: foreground,
              tabular: true,
            ),
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
          ),
          if (plays case final count?)
            Align(
              alignment: AlignmentDirectional.bottomEnd,
              child: Text(
                count == 0 ? s.historySilent : s.historyPlaysCount(count),
                style: m.type(
                  11,
                  color: selected || !enabled ? foreground : m.secondary,
                  tabular: true,
                ),
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
              ),
            ),
        ],
      ),
    );
    return enabled
        ? HistoryAction(
            onPressed: onPressed!,
            label: label,
            tooltip: label,
            focusNode: focusNode,
            selected: selected,
            reveal: true,
            child: tile,
          )
        : Semantics(
            button: true,
            enabled: false,
            excludeSemantics: true,
            label: label,
            child: tile,
          );
  }
}
