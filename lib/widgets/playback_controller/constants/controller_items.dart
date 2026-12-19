import 'package:flutter/services.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../directional_input/directional_menu_flyout_sub_item.dart';
import '../../../utils/l10n.dart';
import '../../../utils/format_shortcut.dart';
import '../../../utils/platform.dart';
import '../../../bindings/bindings.dart';
import '../../../utils/api/play_play.dart';
import '../../../utils/api/play_mode.dart';
import '../../../utils/api/play_next.dart';
import '../../../utils/api/play_pause.dart';
import '../../../utils/api/play_previous.dart';
import '../../../utils/dialogs/play_queue_dialog.dart';
import '../../../utils/dialogs/play_on/play_on_dialog.dart';
import '../../../utils/settings_manager.dart';
import '../../../widgets/playback_controller/fullscreen_button.dart';
import '../../../providers/status.dart';
import '../../../providers/volume.dart';
import '../../../providers/full_screen.dart';
import '../../../providers/visualizer_scenes.dart';
import '../../../providers/responsive_providers.dart';
import '../../../providers/visualizer_lab.dart';
import '../../../providers/renderer_attachment.dart';
import '../../../providers/request_capabilities.dart';
import '../../../providers/playing_item_capabilities.dart';
import '../../../providers/library_open_state.dart';
import '../../../utils/visualizer_supported.dart';

import '../lyric_button.dart';
import '../next_button.dart';
import '../volume_button.dart';
import '../visualizer_lab_button.dart';
import '../queue_button.dart';
import '../previous_button.dart';
import '../cover_wall_button.dart';
import '../play_pause_button.dart';
import '../playback_mode_button.dart';

/// Builds the overflow menu flyout item for a playback controller [entry].
typedef ControllerFlyoutEntryBuilder =
    Future<MenuFlyoutItem> Function(
      BuildContext context,
      ControllerEntry entry,
    );

class ControllerEntry {
  final String id;
  final IconData Function(BuildContext context) icon;
  final String Function(BuildContext context) titleBuilder;
  final String Function(BuildContext context) subtitleBuilder;
  final String Function(BuildContext context) tooltipBuilder;
  final Widget Function(BuildContext context, List<Shadow>? shadows)
  controllerButtonBuilder;
  final ControllerFlyoutEntryBuilder _flyoutEntryBuilder;
  final List<SingleActivator>? shortcuts;
  final void Function(BuildContext context)? onShortcut;

  /// Whether the entry is offered now; an entry that is not is left out of the
  /// controller, its menu and the settings page.
  final bool Function(BuildContext context) isAvailable;

  /// What the current target allows for this control; see `CapabilityGate`.
  final RequestCapability Function(BuildContext context, bool listen)
  capability;

  ControllerEntry({
    required this.id,
    required this.icon,
    required this.titleBuilder,
    required this.subtitleBuilder,
    required this.tooltipBuilder,
    required this.controllerButtonBuilder,
    required ControllerFlyoutEntryBuilder flyoutEntryBuilder,
    required this.shortcuts,
    required this.onShortcut,
    this.isAvailable = _alwaysAvailable,
    this.capability = _alwaysCapable,
  }) : _flyoutEntryBuilder = flyoutEntryBuilder;

  /// Builds the flyout menu item for this entry.
  Future<MenuFlyoutItem> flyoutEntryBuilder(BuildContext context) =>
      _flyoutEntryBuilder(context, this);

  /// Formats this entry's display shortcut hint for [platform] and [device],
  /// or returns `null` when no hint should be shown.
  String? shortcutHint({TargetPlatform? platform, IosDevice? device}) =>
      formatShortcutHint(shortcuts, platform: platform, device: device);

  /// Builds the flyout menu label, including a [ShortcutText] only when
  /// [shortcutHint] is non-null.
  Widget buildFlyoutLabel(
    String label, {
    TargetPlatform? platform,
    IosDevice? device,
  }) {
    final hint = shortcutHint(platform: platform, device: device);
    if (hint == null) return Text(label);
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceBetween,
      children: [Text(label), ShortcutText(hint)],
    );
  }
}

RequestCapability _alwaysCapable(BuildContext context, bool listen) =>
    const RequestCapabilityAvailable();

bool _alwaysAvailable(BuildContext context) => true;

/// Whether the cover wall shows the visualizer, which renames its entry.
bool _coverWallShowsVisualizer(BuildContext context, {bool listen = true}) =>
    Provider.of<VisualizerScenesProvider>(
      context,
      listen: listen,
    ).showVisualizer;

String _coverWallTitle(BuildContext context, {bool listen = true}) =>
    _coverWallShowsVisualizer(context, listen: listen)
    ? S.of(context).visualizer
    : S.of(context).coverWall;

/// Pauses what is playing, and plays what is not. Returns whether it asked
/// for either: nothing is asked for while there is nothing ready to play, or
/// while what the app controls does not take the request.
bool togglePlayPause(BuildContext context) {
  final statusProvider = Provider.of<PlaybackStatusProvider>(
    context,
    listen: false,
  );
  if (statusProvider.notReady) return false;

  final capability = playPauseCapabilityFor(context, listen: false);
  if (capability is RequestCapabilityHidden ||
      capability is RequestCapabilityDisabled) {
    return false;
  }

  if (statusProvider.playbackStatus.state == PlaybackState.playing) {
    playPause();
  } else {
    playPlay();
  }
  return true;
}

List<ControllerEntry> controllerItems = [
  ControllerEntry(
    id: 'previous',
    capability: (context, listen) => capabilityForRequest(
      context,
      (capabilities) => capabilities.previousRequest,
      listen: listen,
    ),
    icon: (context) => Symbols.skip_previous,
    titleBuilder: (context) => S.of(context).previous,
    subtitleBuilder: (context) => S.of(context).previousSubtitle,
    shortcuts: [
      const SingleActivator(LogicalKeyboardKey.arrowLeft, control: true),
    ],
    onShortcut: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      if (notReady) return;

      final capability = capabilityForRequest(
        context,
        (capabilities) => capabilities.previousRequest,
        listen: false,
      );
      if (capability is RequestCapabilityHidden ||
          capability is RequestCapabilityDisabled) {
        return;
      }

      playPrevious();
    },
    tooltipBuilder: (context) => S.of(context).previous,
    controllerButtonBuilder: (context, shadows) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      return PreviousButton(disabled: notReady, shadows: shadows);
    },
    flyoutEntryBuilder: (context, entry) async {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      return MenuFlyoutItem(
        leading: const Icon(Symbols.skip_previous),
        text: entry.buildFlyoutLabel(S.of(context).previous),
        onPressed: notReady
            ? null
            : () {
                playPrevious();
              },
      );
    },
  ),
  ControllerEntry(
    id: 'toggle',
    capability: (context, listen) =>
        playPauseCapabilityFor(context, listen: listen),
    icon: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );

      if (statusProvider.playbackStatus.state == PlaybackState.playing) {
        return Symbols.pause;
      } else {
        return Symbols.play_arrow;
      }
    },
    titleBuilder: (context) => S.of(context).playPause,
    subtitleBuilder: (context) => S.of(context).playPauseSubtitle,
    shortcuts: [
      const SingleActivator(LogicalKeyboardKey.space),
      const SingleActivator(LogicalKeyboardKey.keyP, control: true),
    ],
    onShortcut: togglePlayPause,
    tooltipBuilder: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final status = statusProvider.playbackStatus;

      return status.state == PlaybackState.playing
          ? S.of(context).pause
          : S.of(context).play;
    },
    controllerButtonBuilder: (context, shadows) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final status = statusProvider.playbackStatus;
      final notReady = statusProvider.notReady;

      return PlayPauseButton(
        disabled: notReady,
        state: status.state,
        shadows: shadows,
      );
    },
    flyoutEntryBuilder: (context, entry) async {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final status = statusProvider.playbackStatus;
      final notReady = statusProvider.notReady;

      return MenuFlyoutItem(
        leading: status.state == PlaybackState.playing
            ? const Icon(Symbols.pause)
            : const Icon(Symbols.play_arrow),
        text: entry.buildFlyoutLabel(
          status.state == PlaybackState.playing
              ? S.of(context).pause
              : S.of(context).play,
        ),
        onPressed: notReady
            ? null
            : () {
                status.state == PlaybackState.playing
                    ? playPause()
                    : playPlay();
              },
      );
    },
  ),
  ControllerEntry(
    id: 'next',
    capability: (context, listen) => capabilityForRequest(
      context,
      (capabilities) => capabilities.nextRequest,
      listen: listen,
    ),
    icon: (context) => Symbols.skip_next,
    titleBuilder: (context) => S.of(context).next,
    subtitleBuilder: (context) => S.of(context).nextSubtitle,
    shortcuts: [
      const SingleActivator(LogicalKeyboardKey.arrowRight, control: true),
    ],
    onShortcut: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      if (notReady) return;

      final capability = capabilityForRequest(
        context,
        (capabilities) => capabilities.nextRequest,
        listen: false,
      );
      if (capability is RequestCapabilityHidden ||
          capability is RequestCapabilityDisabled) {
        return;
      }

      playNext();
    },
    tooltipBuilder: (context) => S.of(context).next,
    controllerButtonBuilder: (context, shadows) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      return NextButton(disabled: notReady, shadows: shadows);
    },
    flyoutEntryBuilder: (context, entry) async {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final notReady = statusProvider.notReady;

      return MenuFlyoutItem(
        leading: const Icon(Symbols.skip_next),
        text: entry.buildFlyoutLabel(S.of(context).next),
        onPressed: notReady
            ? null
            : () {
                playNext();
              },
      );
    },
  ),
  ControllerEntry(
    id: 'volume',
    capability: (context, listen) => capabilityForRequest(
      context,
      (capabilities) => capabilities.volumeRequest,
      listen: listen,
    ),
    icon: (context) {
      final volumeProvider = Provider.of<VolumeProvider>(context);

      return volumeProvider.volume > 0.3
          ? Symbols.volume_up
          : volumeProvider.volume > 0
          ? Symbols.volume_down
          : Symbols.volume_mute;
    },
    titleBuilder: (context) => S.of(context).volume,
    subtitleBuilder: (context) => S.of(context).volumeSubtitle,
    shortcuts: [],
    onShortcut: null,
    tooltipBuilder: (context) => S.of(context).volume,
    controllerButtonBuilder: (context, shadows) =>
        VolumeButton(shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      final volumeProvider = Provider.of<VolumeProvider>(
        context,
        listen: false,
      );

      return MenuFlyoutItem(
        leading: Icon(
          volumeProvider.volume > 0.3
              ? Symbols.volume_up
              : volumeProvider.volume > 0
              ? Symbols.volume_down
              : Symbols.volume_mute,
        ),
        text: Consumer<VolumeProvider>(
          builder: (context, volumeProvider, _) =>
              volumeProvider.showsSystemVolumeView
              // The system's volume view, as it is: scaling a platform view is not safe.
              ? const SizedBox(
                  width: 148,
                  height: 36,
                  child: VolumeController(
                    width: 148,
                    height: 36,
                    vertical: false,
                  ),
                )
              : SizedBox(
                  width: 100,
                  height: 20,
                  child: Stack(
                    alignment: Alignment.centerLeft,
                    clipBehavior: Clip.none,
                    children: [
                      Positioned(
                        top: 0,
                        left: -24.0,
                        right: -28.0,
                        child: Transform.scale(
                          scale: 0.8,
                          child: const VolumeController(
                            width: 120,
                            height: 20,
                            vertical: false,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
        ),
        onPressed: () {},
      );
    },
  ),
  ControllerEntry(
    id: 'mode',
    capability: (context, listen) => capabilityForRequest(
      context,
      (capabilities) => capabilities.setPlaybackModeRequest,
      listen: listen,
    ),
    icon: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );

      final PlaybackMode currentMode =
          statusProvider.playbackStatus.playbackMode ?? PlaybackMode.sequential;

      return modeToIcon(currentMode);
    },
    titleBuilder: (context) => S.of(context).playbackMode,
    subtitleBuilder: (context) => S.of(context).playbackModeSubtitle,
    tooltipBuilder: (context) {
      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final status = statusProvider.playbackStatus;

      final currentMode = status.playbackMode ?? PlaybackMode.sequential;

      return modeToLabel(context, currentMode);
    },
    controllerButtonBuilder: (context, shadows) =>
        PlaybackModeButton(shadows: shadows),
    shortcuts: [],
    onShortcut: null,
    flyoutEntryBuilder: (context, entry) async {
      Typography typography = FluentTheme.of(context).typography;
      Color accentColor = Color.alphaBlend(
        FluentTheme.of(context).inactiveColor.withAlpha(100),
        FluentTheme.of(context).accentColor,
      );

      final statusProvider = Provider.of<PlaybackStatusProvider>(
        context,
        listen: false,
      );
      final status = statusProvider.playbackStatus;

      final currentMode = status.playbackMode ?? PlaybackMode.sequential;

      // Retrieve disabled modes
      List<dynamic>? storedDisabledModes = await SettingsManager()
          .getValue<List<dynamic>>('disabled_playback_modes');
      List<PlaybackMode> disabledModes = storedDisabledModes != null
          ? storedDisabledModes
                .map((index) => PlaybackMode.values[index])
                .toList()
          : [];

      // Filter available modes
      List<PlaybackMode> availableModes = PlaybackMode.values
          .where((mode) => !disabledModes.contains(mode))
          .toList();

      // Ensure at least sequential mode is available
      if (availableModes.isEmpty) {
        availableModes.add(PlaybackMode.sequential);
      }

      return DirectionalMenuFlyoutSubItem(
        leading: Icon(modeToIcon(currentMode)),
        text: context.mounted ? Text(S.of(context).mode) : Text(""),
        items: (_) => availableModes.map((x) {
          final isCurrent = x == currentMode;
          final color = isCurrent ? accentColor : null;
          return MenuFlyoutItem(
            text: Text(
              modeToLabel(context, x),
              style: typography.body?.apply(color: color),
            ),
            leading: Icon(modeToIcon(x), color: color),
            onPressed: () {
              playMode(x);
            },
          );
        }).toList(),
      );
    },
  ),
  ControllerEntry(
    id: 'playlist',
    icon: (context) => Symbols.list_alt,
    titleBuilder: (context) => S.of(context).playlist,
    subtitleBuilder: (context) => S.of(context).playlistSubtitle,
    shortcuts: [const SingleActivator(LogicalKeyboardKey.keyQ, control: true)],
    onShortcut: (context) {
      showPlayQueueDialog(context);
    },
    tooltipBuilder: (context) => S.of(context).playlist,
    // Fluent adds a MouseRegion under the tooltip when a mouse connects.
    // Preserve the open queue when its toolbar button moves under that region.
    controllerButtonBuilder: (context, shadows) =>
        QueueButton(key: GlobalObjectKey(context), shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      return MenuFlyoutItem(
        leading: const Icon(Symbols.list_alt),
        text: entry.buildFlyoutLabel(S.of(context).playlist),
        onPressed: () {
          showPlayQueueDialog(context);
        },
      );
    },
  ),
  ControllerEntry(
    id: 'play_on',
    icon: (context) => Symbols.cast,
    titleBuilder: (context) => S.of(context).playOn,
    subtitleBuilder: (context) => S.of(context).playOnSubtitle,
    shortcuts: null,
    onShortcut: null,
    tooltipBuilder: (context) {
      final remotePath = Provider.of<LibraryOpenStateProvider>(
        context,
      ).isRemoteControl;
      if (remotePath) {
        return S.of(context).playOnFixedToRemote;
      }
      final renderer = Provider.of<RendererAttachmentProvider>(
        context,
      ).renderer;
      return renderer == null
          ? S.of(context).playOn
          : S.of(context).playOnPlayingOn(renderer.alias);
    },
    controllerButtonBuilder: (context, shadows) => const PlayOnButton(),
    flyoutEntryBuilder: (context, entry) async {
      final remotePath = Provider.of<LibraryOpenStateProvider>(
        context,
        listen: false,
      ).isRemoteControl;
      return MenuFlyoutItem(
        leading: const Icon(Symbols.cast),
        text: entry.buildFlyoutLabel(S.of(context).playOn),
        onPressed: remotePath
            ? null
            : () {
                showPlayOnDialog(context);
              },
      );
    },
  ),
  ControllerEntry(
    id: 'hidden',
    icon: (context) => Symbols.hide_source,
    titleBuilder: (context) => S.of(context).hidden,
    subtitleBuilder: (context) => S.of(context).hiddenSubtitle,
    shortcuts: [],
    onShortcut: null,
    tooltipBuilder: (context) => S.of(context).hidden,
    controllerButtonBuilder: (context, shadows) => Container(),
    flyoutEntryBuilder: (context, entry) async {
      return MenuFlyoutItem(
        leading: const Icon(Symbols.hide),
        text: Text(S.of(context).hidden),
        onPressed: () {},
      );
    },
  ),
  ControllerEntry(
    id: 'cover_wall',
    icon: (context) =>
        _coverWallShowsVisualizer(context) ? Symbols.graphic_eq : Symbols.photo,
    titleBuilder: (context) => _coverWallTitle(context),
    subtitleBuilder: (context) => _coverWallShowsVisualizer(context)
        ? S.of(context).coverWallVisualizerSubtitle
        : S.of(context).coverWallSubtitle,
    shortcuts: [const SingleActivator(LogicalKeyboardKey.keyN, alt: true)],
    onShortcut: (context) {
      showCoverArtWall();
    },
    tooltipBuilder: (context) => _coverWallTitle(context),
    controllerButtonBuilder: (context, shadows) =>
        CoverWallButton(shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      final visualizer = _coverWallShowsVisualizer(context, listen: false);
      return MenuFlyoutItem(
        leading: Icon(visualizer ? Symbols.graphic_eq : Symbols.photo),
        text: entry.buildFlyoutLabel(_coverWallTitle(context, listen: false)),
        onPressed: () {
          showCoverArtWall();
        },
      );
    },
  ),
  ControllerEntry(
    id: 'lyric',
    // An item whose library has no lyrics for it offers none.
    capability: (context, listen) => playingItemCapability(
      context,
      (capabilities) => capabilities.getLyricByTrackIdRequest,
      listen: listen,
    ),
    icon: (context) => Symbols.lyrics,
    titleBuilder: (context) => S.of(context).lyrics,
    subtitleBuilder: (context) => S.of(context).lyricsSubtitle,
    shortcuts: [const SingleActivator(LogicalKeyboardKey.keyL, control: true)],
    onShortcut: (context) {
      showLyrics();
    },
    tooltipBuilder: (context) => S.of(context).lyrics,
    controllerButtonBuilder: (context, shadows) =>
        LyricsButton(shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      return MenuFlyoutItem(
        leading: const Icon(Symbols.lyrics),
        text: entry.buildFlyoutLabel(S.of(context).lyrics),
        onPressed: () {
          showLyrics();
        },
      );
    },
  ),
  ControllerEntry(
    id: 'fullscreen',
    // An app on a television always fills the screen.
    isAvailable: (context) => !isTvOS,
    icon: (context) {
      final fullScreen = Provider.of<FullScreenProvider>(context);

      return fullScreen.isFullScreen
          ? Symbols.fullscreen_exit
          : Symbols.fullscreen;
    },
    titleBuilder: (context) => S.of(context).fullscreen,
    subtitleBuilder: (context) => S.of(context).fullscreenSubtitle,
    shortcuts: [const SingleActivator(LogicalKeyboardKey.f11)],
    onShortcut: (context) {
      final fullScreen = Provider.of<FullScreenProvider>(
        context,
        listen: false,
      );

      fullScreen.setFullScreen(!fullScreen.isFullScreen);
    },
    tooltipBuilder: (context) => S.of(context).fullscreen,
    controllerButtonBuilder: (context, shadows) =>
        FullScreenButton(shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      final fullScreen = Provider.of<FullScreenProvider>(
        context,
        listen: false,
      );

      return MenuFlyoutItem(
        leading: fullScreen.isFullScreen
            ? const Icon(Symbols.fullscreen_exit)
            : const Icon(Symbols.fullscreen),
        text: entry.buildFlyoutLabel(S.of(context).fullscreen),
        onPressed: () {
          fullScreen.setFullScreen(!fullScreen.isFullScreen);
        },
      );
    },
  ),
  ControllerEntry(
    id: 'visualizer_lab',
    icon: (context) => Symbols.science,
    titleBuilder: (context) => S.of(context).visualizerLab,
    subtitleBuilder: (context) => S.of(context).visualizerLabSubtitle,
    shortcuts: [],
    onShortcut: (context) {
      toggleVisualizerLab(context);
    },
    // Only where the controller is a bar: the zune, car, band and dock layouts
    // have none to move. The lab is worked with a pointer, which a remote does
    // not have.
    isAvailable: (context) =>
        isVisualizerSupported &&
        !usesDirectionalInput &&
        context.select<VisualizerLabProvider, bool>((p) => p.enabled) &&
        context.select<VisualizerScenesProvider, bool>(
          (p) => p.showVisualizer,
        ) &&
        context.select<ResponsiveProvider, bool>(visualizerLabFits),
    tooltipBuilder: (context) => S.of(context).visualizerLab,
    controllerButtonBuilder: (context, shadows) =>
        VisualizerLabButton(shadows: shadows),
    flyoutEntryBuilder: (context, entry) async {
      return MenuFlyoutItem(
        leading: const Icon(Symbols.science),
        text: entry.buildFlyoutLabel(S.of(context).visualizerLab),
        onPressed: () {
          toggleVisualizerLab(context);
        },
      );
    },
  ),
];

class ShortcutText extends StatelessWidget {
  const ShortcutText(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    return Text(
      text,
      style: theme.typography.caption?.apply(
        color: theme.resources.textFillColorPrimary.withAlpha(80),
      ),
    );
  }
}
