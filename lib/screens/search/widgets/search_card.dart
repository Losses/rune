import 'dart:math';

import 'package:fluent_ui/fluent_ui.dart';

import '../../../utils/router/router_aware_flyout_controller.dart';
import '../../../widgets/ax_pressure.dart';
import '../../../widgets/hover_opacity.dart';
import '../../../widgets/ax_reveal/ax_reveal.dart';
import '../../../widgets/context_menu_wrapper.dart';
import '../../../providers/responsive_providers.dart';

/// Supplies a known square leading size to descendant [SearchCard] widgets,
/// avoiding a per-item [LayoutBuilder] inside search result grids.
class SearchCardCellSize extends InheritedWidget {
  final double size;

  const SearchCardCellSize({
    super.key,
    required this.size,
    required super.child,
  });

  static double? maybeOf(BuildContext context) {
    return context
        .dependOnInheritedWidgetOfExactType<SearchCardCellSize>()
        ?.size;
  }

  @override
  bool updateShouldNotify(SearchCardCellSize oldWidget) =>
      oldWidget.size != size;
}

abstract class SearchCard extends StatefulWidget {
  final int index;
  final double? cellSize;

  const SearchCard({super.key, required this.index, this.cellSize});
}

abstract class SearchCardState<T extends SearchCard> extends State<T> {
  final contextController = RouterAwareFlyoutController();
  final contextAttachKey = GlobalKey();

  int getItemId();

  String getItemTitle();

  Widget buildLeadingWidget(double size);

  void onPressed(BuildContext context);

  void onMiddleClick(BuildContext context, Offset position);

  void onContextMenu(BuildContext context, Offset position);

  @override
  void dispose() {
    super.dispose();
    contextController.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ContextMenuWrapper(
      contextAttachKey: contextAttachKey,
      contextController: contextController,
      onMiddleClick: (position) => onMiddleClick(context, position),
      onContextMenu: (position) => onContextMenu(context, position),
      child: AxPressure(
        child: DeviceTypeBuilder(
          deviceType: const [
            DeviceType.dock,
            DeviceType.belt,
            DeviceType.band,
            DeviceType.zune,
            DeviceType.tv
          ],
          builder: (context, deviceType) {
            final knownSize =
                widget.cellSize ?? SearchCardCellSize.maybeOf(context);
            if (deviceType == DeviceType.dock ||
                deviceType == DeviceType.band ||
                deviceType == DeviceType.belt) {
              return Padding(
                padding: const EdgeInsets.symmetric(
                  vertical: 1,
                  horizontal: 2,
                ),
                child: Button(
                  style: const ButtonStyle(
                    padding: WidgetStatePropertyAll(EdgeInsets.all(0)),
                  ),
                  onPressed: () => onPressed(context),
                  child: knownSize != null
                      ? ClipRRect(
                          borderRadius: BorderRadius.circular(3),
                          child: buildLeadingWidget(knownSize),
                        )
                      : ClipRRect(
                          borderRadius: BorderRadius.circular(3),
                          child: LayoutBuilder(
                            builder: (context, constraints) {
                              final size = min(
                                constraints.maxWidth,
                                constraints.maxHeight,
                              );
                              return buildLeadingWidget(size);
                            },
                          ),
                        ),
                ),
              );
            }

            if (deviceType == DeviceType.zune) {
              final typography = FluentTheme.of(context).typography;

              return Button(
                style: const ButtonStyle(
                  padding: WidgetStatePropertyAll(
                    EdgeInsets.symmetric(vertical: 4),
                  ),
                  backgroundColor: WidgetStatePropertyAll(Colors.transparent),
                  shape: WidgetStatePropertyAll(RoundedRectangleBorder()),
                ),
                onPressed: () => onPressed(context),
                child: Row(
                  children: [
                    SizedBox(
                      width: 40,
                      height: 40,
                      child: buildLeadingWidget(40),
                    ),
                    Expanded(
                      child: Padding(
                        padding: const EdgeInsets.all(8),
                        child: HoverOpacity(
                          child: Text(
                            getItemTitle(),
                            style: typography.bodyLarge
                                ?.apply(fontSizeFactor: 0.9),
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              );
            }

            Widget buildCardRow(double size) {
              return Row(
                children: [
                  ClipRRect(
                    borderRadius: const BorderRadius.horizontal(
                      left: Radius.circular(3),
                    ),
                    child: buildLeadingWidget(size),
                  ),
                  Expanded(
                    child: Padding(
                      padding: const EdgeInsets.all(8),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        mainAxisAlignment: MainAxisAlignment.center,
                        children: [
                          Text(
                            getItemTitle(),
                            overflow: TextOverflow.ellipsis,
                          ),
                        ],
                      ),
                    ),
                  ),
                ],
              );
            }

            return AxReveal0(
              child: Button(
                style: const ButtonStyle(
                  padding: WidgetStatePropertyAll(EdgeInsets.all(0)),
                ),
                onPressed: () => onPressed(context),
                child: knownSize != null
                    ? buildCardRow(knownSize)
                    : LayoutBuilder(
                        builder: (context, constraints) {
                          final size = min(
                            constraints.maxWidth,
                            constraints.maxHeight,
                          );
                          return buildCardRow(size);
                        },
                      ),
              ),
            );
          },
        ),
      ),
    );
  }
}
