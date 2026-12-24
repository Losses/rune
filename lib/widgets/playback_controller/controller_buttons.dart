import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/fetch_flyout_items.dart';
import '../../bindings/bindings.dart';
import '../../utils/is_cover_art_wall_layout.dart';
import '../../utils/kept_clear.dart';
import '../../utils/playing_item.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../utils/unavailable_menu_entry.dart';
import '../../widgets/ax_reveal/ax_reveal.dart';
import '../../widgets/playback_controller/constants/controller_items.dart';
import '../../providers/full_screen.dart';
import '../../providers/library_open_state.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/status.dart';
import '../../providers/router_path.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/volume.dart';
import '../capability_gate.dart';
import '../rune_clickable.dart';
import 'next_button.dart';
import 'play_pause_button.dart';
import 'previous_button.dart';
import 'static_menu_flyout.dart';

class ControllerButtons extends StatefulWidget {
  const ControllerButtons({super.key});

  @override
  State<ControllerButtons> createState() => _ControllerButtonsState();
}

typedef _FlyoutCacheKey = ({
  Locale locale,
  String entryIds,
  bool notReady,
  PlaybackState state,
  PlaybackMode? playbackMode,
  PlayingItem? playingItem,
  int volumeBucket,
  bool isRemoteControl,
  bool showVisualizer,
  bool isFullScreen,
  Color accentColor,
  Brightness brightness,
  String requestCapabilitiesKey,
  String lyricCapabilityKey,
});

String _capabilityKey(RequestCapability capability) => switch (capability) {
  RequestCapabilityAvailable() => 'available',
  RequestCapabilityHidden() => 'hidden',
  RequestCapabilityDisabled(:final reason) => 'disabled:${reason.name}',
  _ => capability.runtimeType.toString(),
};

class _ControllerButtonsState extends State<ControllerButtons> {
  Map<String, MenuFlyoutItem> flyoutItems = {};
  _FlyoutCacheKey? _cachedKey;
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

  _FlyoutCacheKey _buildFlyoutCacheKey(Locale locale) {
    final controllerProvider = Provider.of<PlaybackControllerProvider>(
      context,
      listen: false,
    );
    final statusProvider = Provider.of<PlaybackStatusProvider>(
      context,
      listen: false,
    );
    final volumeProvider = Provider.of<VolumeProvider?>(context, listen: false);
    final libraryOpenState = Provider.of<LibraryOpenStateProvider?>(
      context,
      listen: false,
    );
    final visualizerScenes = Provider.of<VisualizerScenesProvider?>(
      context,
      listen: false,
    );
    final fullScreen = Provider.of<FullScreenProvider?>(context, listen: false);
    final requestCapabilities = requestCapabilitiesOf(context, listen: false);
    final theme = FluentTheme.of(context);

    final volume = volumeProvider?.volume ?? 0.0;
    final volumeBucket = volume > 0.3
        ? 2
        : volume > 0
        ? 1
        : 0;

    final requestCapabilitiesKey = requestCapabilities == null
        ? 'none'
        : [
            _capabilityKey(requestCapabilities.previousRequest),
            _capabilityKey(requestCapabilities.playRequest),
            _capabilityKey(requestCapabilities.pauseRequest),
            _capabilityKey(requestCapabilities.nextRequest),
            _capabilityKey(requestCapabilities.volumeRequest),
            _capabilityKey(requestCapabilities.setPlaybackModeRequest),
          ].join('|');

    final lyricCapabilityKey = _capabilityKey(
      playingItemCapability(
        context,
        (capabilities) => capabilities.getLyricByTrackIdRequest,
        listen: false,
      ),
    );

    final status = statusProvider.playbackStatus;
    return (
      locale: locale,
      entryIds: controllerProvider.entries.map((entry) => entry.id).join(','),
      notReady: statusProvider.notReady,
      state: status.state,
      playbackMode: status.playbackMode,
      playingItem: statusProvider.playingItem,
      volumeBucket: volumeBucket,
      isRemoteControl: libraryOpenState?.isRemoteControl ?? false,
      showVisualizer: visualizerScenes?.showVisualizer ?? false,
      isFullScreen: fullScreen?.isFullScreen ?? false,
      accentColor: theme.accentColor,
      brightness: theme.brightness,
      requestCapabilitiesKey: requestCapabilitiesKey,
      lyricCapabilityKey: lyricCapabilityKey,
    );
  }

  Future<void> _fetchFlyoutItems(Locale locale) async {
    currentLocale = locale;
    final cacheKey = _buildFlyoutCacheKey(locale);
    if (cacheKey == _cachedKey && flyoutItems.isNotEmpty) {
      return;
    }

    final Map<String, MenuFlyoutItem> itemMap = await fetchFlyoutItems(context);

    if (!mounted) {
      return;
    }

    final latestKey = _buildFlyoutCacheKey(locale);
    _cachedKey = latestKey == cacheKey ? cacheKey : null;
    setState(() {
      flyoutItems = itemMap;
    });
  }

  final _menuController = RouterAwareFlyoutController();

  Widget _buildEntryButton(ControllerEntry entry) {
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
    final layout = context
        .select<ResponsiveProvider, ({bool mini, bool isPhone})>(
          (r) => (
            mini: r.smallerOrEqualTo(DeviceType.mobile),
            isPhone: r.smallerOrEqualTo(DeviceType.phone),
          ),
        );
    final miniLayout = layout.mini;

    final controllerProvider = Provider.of<PlaybackControllerProvider>(context);

    final isCoverArtWall = context.select<RouterPathProvider, bool>(
      (p) => isCoverArtWallLayout(p.path),
    );

    final coverArtWallLayout = layout.isPhone && isCoverArtWall;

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
                  if (!context.mounted) return;

                  _menuController.showFlyout(
                    builder: (context) {
                      return RepaintBoundary(
                        child: Container(
                          constraints: const BoxConstraints(maxWidth: 200),
                          child: StaticMenuFlyout(
                            invalidationKey: _cachedKey,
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
