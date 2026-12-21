import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/l10n.dart';
import '../../utils/settings_page_padding.dart';
import '../../widgets/pointer_adaptive_reorderable_list.dart';
import '../../widgets/unavailable_page_on_band.dart';
import '../../widgets/settings/settings_button.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';

class SettingsMediaControllerPage extends StatefulWidget {
  const SettingsMediaControllerPage({super.key});

  @override
  State<SettingsMediaControllerPage> createState() =>
      _SettingsMediaControllerPageState();
}

class _SettingsMediaControllerPageState
    extends State<SettingsMediaControllerPage> {
  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    final playbackController = Provider.of<PlaybackControllerProvider>(context);
    final entries = playbackController.availableEntries(context);

    return PageContentFrame(
      builder: (context) => UnavailablePageOnBand(
        child: SettingsPagePadding(
          child: DeviceTypeBuilder(
            deviceType: const [DeviceType.phone, DeviceType.tv],
            builder: (context, deviceType) {
              final horizontalPadding = deviceType == DeviceType.phone ? 2.0 : 8.0;
              return CustomScrollView(
                slivers: [
                  SliverPadding(
                    padding: getScrollContainerPadding(
                      context,
                    ).add(EdgeInsets.symmetric(horizontal: horizontalPadding)),
                    sliver: SliverPointerAdaptiveReorderableList(
                      itemCount: entries.length,
                      onReorder: (oldIndex, newIndex) =>
                          playbackController.reorderShown(
                            entries,
                            oldIndex,
                            newIndex,
                          ),
                      itemBuilder: (context, index) {
                        final item = entries[index];
                        return item.id == 'hidden'
                            ? Padding(
                                key: const ValueKey("hidden"),
                                padding: const EdgeInsets.symmetric(
                                  vertical: 12,
                                  horizontal: 8,
                                ),
                                child: Row(
                                  children: [
                                    Expanded(
                                      child: Container(
                                        height: 1,
                                        width: double.infinity,
                                        color: theme.inactiveColor.withAlpha(40),
                                      ),
                                    ),
                                    Padding(
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: 24,
                                      ),
                                      child: Text(
                                        S.of(context).actionMenu,
                                        style: TextStyle(
                                          color: theme.inactiveColor.withAlpha(
                                            160,
                                          ),
                                        ),
                                      ),
                                    ),
                                    Expanded(
                                      child: Container(
                                        height: 1,
                                        width: double.infinity,
                                        color: theme.inactiveColor.withAlpha(40),
                                      ),
                                    ),
                                  ],
                                ),
                              )
                            : SettingsButton(
                                key: ValueKey(item.id),
                                icon: item.icon(context),
                                suffixIcon: Symbols.drag_indicator,
                                title: item.titleBuilder(context),
                                subtitle: item.subtitleBuilder(context),
                                onPressed: () {},
                              );
                      },
                    ),
                  ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}
