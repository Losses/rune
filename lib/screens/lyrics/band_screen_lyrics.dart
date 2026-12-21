import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/playing_item.dart';
import '../../bindings/bindings.dart';
import '../../providers/responsive_providers.dart';

import 'widgets/lyric_display.dart';

class BandScreenLyricsView extends StatefulWidget {
  final PlayingItem? item;
  final List<LyricContentLine> lyrics;
  final int currentTimeMilliseconds;
  final List<int> activeLines;
  final ValueListenable<double> interpolatedTime;
  final WidgetBuilder? displayBuilder;

  const BandScreenLyricsView({
    super.key,
    required this.item,
    required this.lyrics,
    required this.currentTimeMilliseconds,
    required this.activeLines,
    required this.interpolatedTime,
    this.displayBuilder,
  });

  @override
  LibraryHomeListState createState() => LibraryHomeListState();
}

class LibraryHomeListState extends State<BandScreenLyricsView> {
  @override
  Widget build(BuildContext context) {
    if (widget.displayBuilder != null) {
      return widget.displayBuilder!(context);
    }

    final r = Provider.of<ResponsiveProvider>(context);
    final isMini = r.smallerOrEqualTo(DeviceType.dock, false);

    if (isMini) {
      return RotatedBox(
        quarterTurns: 1,
        child: LyricsDisplay(
          key: ValueKey(widget.item),
          lyrics: widget.lyrics,
          currentTimeMilliseconds: widget.currentTimeMilliseconds,
          activeLines: widget.activeLines,
          interpolatedTime: widget.interpolatedTime,
        ),
      );
    }

    return LyricsDisplay(
      key: ValueKey(widget.item),
      lyrics: widget.lyrics,
      currentTimeMilliseconds: widget.currentTimeMilliseconds,
      activeLines: widget.activeLines,
      interpolatedTime: widget.interpolatedTime,
    );
  }
}
