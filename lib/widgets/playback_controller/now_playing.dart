import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/kept_clear.dart';
import '../../utils/playing_item.dart';
import '../../widgets/playback_controller/now_playing_track_cover_art_button.dart';
import '../../providers/status.dart';
import '../../providers/responsive_providers.dart';

import 'conrtoller_progress_bar.dart';
import 'cover_wall_button.dart';
import 'track_title.dart';

class NowPlaying extends StatelessWidget {
  const NowPlaying({super.key});

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);
    final typography = theme.typography;

    final keptClear = context.keptClear;
    final layout = context
        .select<ResponsiveProvider, ({bool mini, bool hideProgress})>(
          (r) => (
            mini: r.smallerOrEqualTo(DeviceType.tablet),
            hideProgress: r.smallerOrEqualTo(DeviceType.phone),
          ),
        );
    final miniLayout = layout.mini;
    final hideProgress = layout.hideProgress;
    final artistStyle = typography.caption?.apply(
      color: theme.inactiveColor.withAlpha(160),
    );

    Widget buildProgress() {
      return Selector<
        PlaybackStatusProvider,
        ({PlayingItem? item, String? title})
      >(
        selector: (_, provider) => (
          item: provider.playingItem,
          title: provider.playbackStatus.title,
        ),
        builder: (context, data, _) {
          return ControllerProgressBar(
            item: data.item,
            title: data.title,
          );
        },
      );
    }

    return SizedBox.expand(
      child: Align(
        alignment: miniLayout ? Alignment.centerLeft : Alignment.center,
        child: miniLayout
            ? Row(
                children: [
                  SizedBox(width: 16 + keptClear.left),
                  const NowPlayingTrackCoverArtButton(size: 48),
                  if (hideProgress) const SizedBox(width: 10),
                  hideProgress
                      ? Expanded(
                          child: ConstrainedBox(
                            constraints: const BoxConstraints(maxWidth: 116),
                            child:
                                Selector<
                                  PlaybackStatusProvider,
                                  ({String title, String artist})
                                >(
                                  selector: (_, provider) => (
                                    title: provider.playbackStatus.title ?? "",
                                    artist:
                                        provider.playbackStatus.artist ?? "",
                                  ),
                                  builder: (context, data, _) {
                                    return Column(
                                      mainAxisAlignment:
                                          MainAxisAlignment.center,
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      children: [
                                        TrackTitle(
                                          title: data.title,
                                          style: typography.body,
                                          onPressed: showCoverArtWall,
                                        ),
                                        const SizedBox(height: 4),
                                        Text(
                                          data.artist,
                                          overflow: TextOverflow.ellipsis,
                                          style: artistStyle,
                                        ),
                                      ],
                                    );
                                  },
                                ),
                          ),
                        )
                      : buildProgress(),
                  if (hideProgress) const SizedBox(width: 88),
                ],
              )
            : buildProgress(),
      ),
    );
  }
}
