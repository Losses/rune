import 'dart:async';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../config/animation.dart';
import '../../bindings/bindings.dart';
import '../../utils/playing_item.dart';
import '../../widgets/belt_container.dart';
import '../../widgets/smooth_horizontal_scroll.dart';
import '../../widgets/start_screen/band_link_tile.dart';
import '../../widgets/start_screen/providers/start_screen_layout_manager.dart';
import '../../providers/playing_item_capabilities.dart';
import '../../providers/request_capabilities.dart';
import '../../providers/status.dart';
import '../../providers/volume.dart';
import '../../providers/playback_controller.dart';
import '../../providers/responsive_providers.dart';
import '../../widgets/capability_gate.dart';

class BandScreenCoverWallView extends StatefulWidget {
  const BandScreenCoverWallView({super.key});

  @override
  LibraryHomeListState createState() => LibraryHomeListState();
}

class LibraryHomeListState extends State<BandScreenCoverWallView> {
  final layoutManager = StartScreenLayoutManager();
  Timer? _startupTimer;

  @override
  void dispose() {
    _startupTimer?.cancel();
    _startupTimer = null;
    layoutManager.dispose();
    super.dispose();
  }

  @override
  void initState() {
    super.initState();

    _startupTimer = Timer(
      Duration(milliseconds: gridAnimationDelay),
      () => layoutManager.playAnimations(),
    );
  }

  @override
  Widget build(BuildContext context) {
    final controllers = Provider.of<PlaybackControllerProvider>(context);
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
    Provider.of<VolumeProvider>(context);

    final children = controllers
        .availableEntries(context)
        .where((x) => x.onShortcut != null)
        .where(
          (item) => item.capability(context, false) is! RequestCapabilityHidden,
        )
        .map(
          (item) => Padding(
            padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 1),
            child: AspectRatio(
              aspectRatio: 1,
              child: CapabilityGate(
                capability: item.capability(context, false),
                child: BandLinkTile(
                  title: item.titleBuilder(context),
                  onPressed: () {
                    final fn = item.onShortcut;
                    if (fn != null) {
                      fn(context);
                    }
                  },
                  icon: item.icon(context),
                ),
              ),
            ),
          ),
        )
        .toList();

    return DeviceTypeBuilder(
      deviceType: const [
        DeviceType.band,
        DeviceType.belt,
        DeviceType.dock,
        DeviceType.tv,
        DeviceType.station,
      ],
      builder: (context, activeBreakpoint) {
        if (activeBreakpoint == DeviceType.dock) {
          return SingleChildScrollView(child: Column(children: children));
        }

        if (activeBreakpoint == DeviceType.belt) {
          return BeltContainer(
            child: SmoothHorizontalScroll(
              builder: (context, controller) {
                return SingleChildScrollView(
                  controller: controller,
                  scrollDirection: Axis.horizontal,
                  child: Row(children: children),
                );
              },
            ),
          );
        }

        return SmoothHorizontalScroll(
          builder: (context, controller) {
            return SingleChildScrollView(
              controller: controller,
              scrollDirection: Axis.horizontal,
              child: Row(children: children),
            );
          },
        );
      },
    );
  }
}
