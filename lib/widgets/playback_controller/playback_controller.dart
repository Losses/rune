import 'dart:io';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/is_cover_art_wall_layout.dart';
import '../../providers/router_path.dart';
import '../../providers/responsive_providers.dart';
import '../../providers/linux_custom_window_controls.dart';
import '../../providers/visualizer_lab.dart';
import '../../providers/status.dart';
import '../../providers/volume.dart';
import '../../providers/full_screen.dart';
import '../../providers/visualizer_scenes.dart';
import '../../providers/renderer_attachment.dart';
import '../../providers/library_open_state.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/playback_controller.dart';
import '../../bindings/bindings.dart';
import '../router/static_content_snapshot.dart';
import '../title_bar/drag_move_window_area.dart';
import '../visualizer/lab/lab_mode_builder.dart';

import 'constants/playback_controller_height.dart';

import 'now_playing.dart';
import 'fft_visualize.dart';
import 'controller_buttons.dart';

class PlaybackController extends StatefulWidget {
  const PlaybackController({super.key});

  @override
  PlaybackControllerState createState() => PlaybackControllerState();
}

const scaleY = 0.9;

class PlaybackControllerState extends State<PlaybackController> {
  @override
  void initState() {
    super.initState();
  }

  @override
  Widget build(BuildContext context) {
    final isCoverArtWall = context.select<RouterPathProvider, bool>(
      (p) => isCoverArtWallLayout(p.path),
    );
    final isPhone = context.select<ResponsiveProvider, bool>(
      (r) => r.smallerOrEqualTo(DeviceType.phone),
    );

    final largeLayout = isCoverArtWall && isPhone;

    // In the lab mode the controller is at the window's top, where the title
    // row was: its empty background moves the window, if the window has no
    // native title bar to do that.
    final dragsWindow = watchVisualizerLabMode(context) &&
        (Platform.isMacOS ||
            Platform.isWindows ||
            (Platform.isLinux &&
                context.watch<LinuxCustomWindowControlsProvider>().enabled));

    final path = context.select<RouterPathProvider, String?>((p) => p.path);
    final buttonsKey = (
      status: context.select<
        PlaybackStatusProvider,
        ({
          PlaybackState state,
          bool ready,
          String? item,
          PlaybackMode? mode,
        })
      >(
        (p) => (
          state: p.playbackStatus.state,
          ready: p.playbackStatus.ready,
          item: p.playbackStatus.item,
          mode: p.playbackStatus.playbackMode,
        ),
      ),
      volume: Provider.of<VolumeProvider?>(context)?.volume,
      fullScreen: Provider.of<FullScreenProvider?>(context)?.isFullScreen,
      showVisualizer:
          Provider.of<VisualizerScenesProvider?>(context)?.showVisualizer,
      labEnabled: Provider.of<VisualizerLabProvider?>(context)?.enabled,
      renderer: Provider.of<RendererAttachmentProvider?>(context)?.renderer,
      isRemoteControl:
          Provider.of<LibraryOpenStateProvider?>(context)?.isRemoteControl,
      requestCapabilities: Provider.of<RequestCapabilitiesProvider?>(context),
      itemCapabilities: Provider.of<PlayingItemCapabilitiesProvider?>(context),
      controllerProvider: Provider.of<PlaybackControllerProvider?>(context),
      path: path,
      isPhone: isPhone,
    );

    return SizedBox(
      height: playbackControllerHeight,
      child: Stack(
        fit: StackFit.expand,
        alignment: Alignment.centerRight,
        children: <Widget>[
          if (dragsWindow) const Positioned.fill(child: DragMoveWindowArea()),
          SizedBox.expand(
            child: Center(
              child: Container(
                constraints: const BoxConstraints(
                  minWidth: 1200,
                  maxWidth: 1600,
                ),
                // The spectrum rises from the window's bottom edge, and in
                // the lab mode, with the controller at the top, it hangs from
                // the top edge: only half of it shows either way.
                child: LabModeBuilder(
                  builder: (context, lab, on, child) => Transform(
                    transform: Matrix4.identity()
                      ..scaleByDouble(1.0, scaleY, 1.0, 1.0)
                      ..translateByDouble(
                        0.0,
                        (1 - scaleY) * 100 * (1 - lab),
                        0.0,
                        1.0,
                      ),
                    // FFTVisualize already wraps its CustomPaint in an inner
                    // RepaintBoundary so each frame repaints only the spectrum
                    // layer without repainting the page behind it.
                    child: IgnorePointer(
                      child: ExcludeSemantics(
                        child: FFTVisualize(
                          alignment: Alignment.lerp(
                            Alignment.topCenter,
                            Alignment.bottomCenter,
                            lab,
                          )!,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
          if (!largeLayout) const RepaintBoundary(child: NowPlaying()),
          RepaintBoundary(
            child: StaticContentSnapshot(
              path: path,
              ignoreRouteAllowlist: true,
              invalidationKey: buttonsKey,
              child: const ControllerButtons(),
            ),
          ),
        ],
      ),
    );
  }
}
