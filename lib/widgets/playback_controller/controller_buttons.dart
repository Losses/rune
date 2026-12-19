import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/fetch_flyout_items.dart';
import '../../bindings/bindings.dart';
import '../../utils/is_cover_art_wall_layout.dart';
import '../../utils/kept_clear.dart';
import '../../utils/playing_item.dart';
import '../../utils/platform.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../utils/unavailable_menu_entry.dart';
import '../../widgets/ax_reveal/ax_reveal.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/status.dart';
import '../../providers/router_path.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../capability_gate.dart';
import '../directional_input/directional_auto_hide.dart';
import '../directional_input/directional_focus.dart';
import '../rune_clickable.dart';
import 'next_button.dart';
import 'play_pause_button.dart';
import 'previous_button.dart';

class ControllerButtons extends StatefulWidget {
  const ControllerButtons({super.key});

  @override
  State<ControllerButtons> createState() => _ControllerButtonsState();
}

class _ControllerButtonsState extends State<ControllerButtons> {
  Map<String, MenuFlyoutItem> flyoutItems = {};
  Locale? currentLocale;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _checkLocaleAndFetchItems();
  }

  void _checkLocaleAndFetchItems() {
    final newLocale = Localizations.localeOf(context);
    if (currentLocale != newLocale) {
      _fetchFlyoutItems(newLocale);
    }
  }

  Future<void> _fetchFlyoutItems(Locale locale) async {
    currentLocale = locale;
    final Map<String, MenuFlyoutItem> itemMap = await fetchFlyoutItems(context);

    if (!context.mounted) {
      return;
    }

    setState(() {
      flyoutItems = itemMap;
    });
  }

  final _menuController = RouterAwareFlyoutController();

  Widget _buildEntryButton(ControllerEntry entry) {
    final button = _buildEntryControl(entry);
    if (entry.id != 'toggle' || !usesDirectionalInput) return button;
    // Controls that were hidden over a view come back with the focus on
    // this one.
    return ValueListenableBuilder<bool>(
      valueListenable: DirectionalAutoHideScope.isActive,
      builder: (context, active, child) =>
          DirectionalInitialFocus(enabled: active, child: child!),
      child: button,
    );
  }

  Widget _buildEntryControl(ControllerEntry entry) {
    final capability = entry.capability(context, false);
    if (capability case RequestCapabilityDisabled(:final reason)
        when entry.id == 'previous' ||
            entry.id == 'next' ||
            entry.id == 'toggle') {
      final status = context.read<PlaybackStatusProvider>();
      final button = switch (entry.id) {
        'previous' => PreviousButton(disabled: true, shadows: null),
        'next' => NextButton(disabled: true, shadows: null),
        _ => PlayPauseButton(
          disabled: true,
          state: status.playbackStatus.state,
          shadows: null,
        ),
      };
      return Tooltip(
        message: capabilityReasonText(context, reason),
        child: AxReveal0(child: button),
      );
    }

    return Tooltip(
      message: entry.tooltipBuilder(context),
      child: CapabilityGate(
        capability: capability,
        child: AxReveal0(child: entry.controllerButtonBuilder(context, null)),
      ),
    );
  }

  @override
  void dispose() {
    super.dispose();
    _menuController.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final keptClear = context.keptClear;
    final miniLayout = Provider.of<ResponsiveProvider>(
      context,
    ).smallerOrEqualTo(DeviceType.mobile);

    final controllerProvider = Provider.of<PlaybackControllerProvider>(context);

    final path = Provider.of<RouterPathProvider>(context).path;

    final coverArtWallLayout =
        Provider.of<ResponsiveProvider>(
          context,
        ).smallerOrEqualTo(DeviceType.phone) &&
        isCoverArtWallLayout(path);

    Provider.of<RequestCapabilitiesProvider?>(context);
    Provider.of<PlayingItemCapabilitiesProvider?>(context);
    context.select<
      PlaybackStatusProvider,
      ({PlaybackState state, bool ready, PlayingItem? item})
    >(
      (provider) => (
        state: provider.playbackStatus.state,
        ready: provider.playbackStatus.ready,
        item: provider.playingItem,
      ),
    );

    final entries = controllerProvider
        .availableEntries(context)
        .where(
          (entry) =>
              entry.capability(context, false) is! RequestCapabilityHidden,
        )
        .toList();
    final miniEntries = [controllerItems[1], controllerItems[2]]
        .where(
          (entry) =>
              entry.capability(context, false) is! RequestCapabilityHidden,
        )
        .toList();
    final hiddenIndex = entries.indexWhere((entry) => entry.id == 'hidden');
    final List<ControllerEntry> visibleEntries = hiddenIndex != -1
        ? entries.sublist(0, hiddenIndex)
        : entries;
    final List<ControllerEntry> hiddenEntries = hiddenIndex != -1
        ? entries.sublist(hiddenIndex + 1)
        : [];

    return Row(
      mainAxisAlignment: coverArtWallLayout
          ? MainAxisAlignment.spaceAround
          : MainAxisAlignment.end,
      children: [
        if (coverArtWallLayout) const SizedBox(width: 8),
        for (final entry
            in (miniLayout && !coverArtWallLayout)
                ? miniEntries
                : visibleEntries)
          _buildEntryButton(entry),
        if (hiddenEntries.isNotEmpty)
          FlyoutTarget(
            controller: _menuController.controller,
            child: AxReveal0(
              child: RuneClickable(
                child: const Icon(Symbols.more_vert),
                onPressed: () async {
                  await _fetchFlyoutItems(Localizations.localeOf(context));

                  _menuController.showFlyout(
                    builder: (context) {
                      return Container(
                        constraints: const BoxConstraints(maxWidth: 200),
                        child: MenuFlyout(
                          items:
                              ((miniLayout && !coverArtWallLayout)
                                      ? entries
                                      : hiddenEntries)
                                  .map(
                                    (x) =>
                                        flyoutItems[x.id] ??
                                        unavailableMenuEntry(context),
                                  )
                                  .toList(),
                        ),
                      );
                    },
                  );
                },
              ),
            ),
          ),
        SizedBox(width: 8 + keptClear.right),
      ],
    );
  }
}
