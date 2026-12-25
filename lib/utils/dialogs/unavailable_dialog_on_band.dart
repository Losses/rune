import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../widgets/band_screen_fallback_button.dart';
import '../../providers/responsive_providers.dart';
import '../../widgets/title_bar/title_bar_metrics.dart';

/// Minimum virtual height used when an open dialog is larger than the window.
const double dialogMinimumViewportHeight = 480;

/// The least height a dialog whose content scrolls is laid out at: room for its
/// title, its buttons and some of the content. A dialog narrower than
/// [_roomyDialogWidth] for its text size gets [_narrowScrollingHeight], since
/// its title and buttons take more rows. The safe area of a folded iPhone Duo on
/// its side is about 317 high at the automatic scale.
const double dialogMinimumScrollingHeight = 300;
const double _narrowScrollingHeight = 440;
const double _roomyDialogWidth = 270;

/// Minimum virtual width used when an open dialog is wider than the viewport.
/// The safe area of a folded iPhone Duo is about 279 wide at the automatic
/// scale; a narrower viewport scrolls the dialog sideways.
const double dialogMinimumViewportWidth = 240;

class UnavailableDialogOnBand extends StatefulWidget {
  const UnavailableDialogOnBand({
    super.key,
    required this.child,
    this.icon,
    required this.$close,
  });

  final IconData? icon;
  final Widget child;
  final void Function(Null) $close;

  @override
  State<UnavailableDialogOnBand> createState() =>
      _UnavailableDialogOnBandState();
}

class _UnavailableDialogOnBandState extends State<UnavailableDialogOnBand> {
  bool _hasShownDialog = false;

  @override
  Widget build(BuildContext context) {
    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.dock,
        DeviceType.belt,
        DeviceType.tv,
      ],
      builder: (context, activeBreakpoint) {
        final compact =
            activeBreakpoint == DeviceType.band ||
            activeBreakpoint == DeviceType.belt ||
            activeBreakpoint == DeviceType.dock;
        if (compact && !_hasShownDialog) {
          return Center(
            child: LayoutBuilder(
              builder: (context, constraint) {
                return BandScreenFallbackButton(
                  icon: Icon(
                    widget.icon ?? Symbols.devices,
                    size: (min(constraint.maxWidth, constraint.maxHeight) * 0.8)
                        .clamp(0, 48),
                  ),
                  onPressed: () => widget.$close(null),
                );
              },
            ),
          );
        }
        _hasShownDialog = true;
        return ScrollableDialogFrame(child: widget.child);
      },
    );
  }
}

/// How [ScrollableDialogFrame] lays a dialog out against the height it can use.
enum DialogFrameHeight {
  /// As high as its content. The frame scrolls the whole dialog when that is
  /// more than the space there is.
  content,

  /// No higher than the space there is, so the title and the buttons stay in
  /// view. Only for a dialog whose content scrolls by itself. The frame scrolls
  /// it only when there is less than the least height for that.
  visible,

  /// Exactly the space there is, for a dialog that fills the window.
  window,
}

/// Keeps a dialog that is already open usable when the window shrinks: one
/// stable subtree, laid out at least [dialogMinimumViewportWidth] wide, that
/// scrolls in both directions rather than unmounting its form or overflowing.
class ScrollableDialogFrame extends StatelessWidget {
  const ScrollableDialogFrame({
    super.key,
    required this.child,
    this.height = DialogFrameHeight.content,
  });

  final Widget child;
  final DialogFrameHeight height;

  @override
  Widget build(BuildContext context) {
    final textScale = MediaQuery.textScalerOf(context).scale(14) / 14;
    return LayoutBuilder(
      builder: (context, constraints) {
        final width = max(dialogMinimumViewportWidth, constraints.maxWidth);
        final visible = constraints.maxHeight;
        final maxHeight = switch (height) {
          DialogFrameHeight.content => double.infinity,
          DialogFrameHeight.visible => max(
            min(width, kDefaultContentDialogConstraints.maxWidth) <
                    _roomyDialogWidth * textScale
                ? _narrowScrollingHeight
                : dialogMinimumScrollingHeight,
            visible,
          ),
          DialogFrameHeight.window => visible,
        };
        return MetaData(
          metaData: ModalDragHitRegion.backdrop,
          behavior: HitTestBehavior.deferToChild,
          child: SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            child: SizedBox(
              width: width,
              child: SingleChildScrollView(
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    minWidth: width,
                    minHeight: visible,
                    maxHeight: maxHeight,
                  ),
                  child: MetaData(
                    metaData: ModalDragHitRegion.content,
                    behavior: HitTestBehavior.deferToChild,
                    child: child,
                  ),
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
