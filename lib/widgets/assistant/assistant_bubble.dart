import 'dart:async';
import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:material_symbols_icons/symbols.dart';
import 'package:provider/provider.dart';

import '../../bindings/bindings.dart';
import '../../providers/status.dart';
import '../../utils/api/get_liked.dart';
import '../../utils/api/play_mode.dart';
import '../../utils/api/play_next.dart';
import '../../utils/api/play_pause.dart';
import '../../utils/api/play_play.dart';
import '../../utils/api/play_previous.dart';
import '../../utils/api/set_liked.dart';
import '../../utils/l10n.dart';
import '../../utils/playing_item.dart';
import '../../utils/process_cover_art_path.dart';
import '../../utils/rune_log.dart';
import '../ax_reveal/ax_reveal.dart';
import '../playback_controller/playback_mode_button.dart';
import 'assistant_bounds.dart';

/// What the assistant's bubble shows. One mechanism opens, sizes and dismisses all
/// of them: the media card, the dialogue and the options.
sealed class AssistantBubbleContent {
  const AssistantBubbleContent();

  /// The box the bubble occupies above the character, in logical pixels.
  Size get boxSize;
}

/// The now-playing card: the cover, the title and artist, the position and the
/// transport controls, inside the same speech shell as the other bubbles.
/// The box hugs its content: cover plus gap plus the control panel, and the
/// stacked rows' own heights, so no padding ever hangs outside the shell.
class AssistantMediaBubble extends AssistantBubbleContent {
  final VoidCallback? onPlayPause;
  final VoidCallback? onPrevious;
  final VoidCallback? onNext;
  final void Function(PlaybackMode next)? onMode;

  const AssistantMediaBubble({
    this.onPlayPause,
    this.onPrevious,
    this.onNext,
    this.onMode,
  });

  @override
  Size get boxSize => const Size(316, 144);
}

/// A line of speech, as an announcement or a greeting.
class AssistantDialogueBubble extends AssistantBubbleContent {
  final String text;

  const AssistantDialogueBubble(this.text);

  @override
  Size get boxSize => const Size(260, 122);
}

/// One choice in the options bubble. A checkbox carries a square marker and
/// toggles; a radio carries the crystal ball and selects one of its group.
class AssistantOption {
  final String label;
  final bool checkbox;
  final bool selected;
  final void Function(bool selected)? onChanged;

  const AssistantOption({
    required this.label,
    this.checkbox = false,
    this.selected = false,
    this.onChanged,
  });
}

/// A prompt with choices, as the reference letter lays them out.
class AssistantOptionsBubble extends AssistantBubbleContent {
  final String prompt;
  final List<AssistantOption> options;

  const AssistantOptionsBubble({required this.prompt, required this.options});

  @override
  Size get boxSize => const Size(240, 202);
}

/// Holds the bubble the assistant shows, if any. The window watches it to sync
/// its input region; a click toggles it and a lost focus hides it.
class AssistantBubbleController extends ChangeNotifier {
  AssistantBubbleContent? _content;

  AssistantBubbleContent? get content => _content;
  bool get isOpen => _content != null;

  void show(AssistantBubbleContent content) {
    _content = content;
    notifyListeners();
  }

  void hide() {
    if (_content == null) return;
    _content = null;
    notifyListeners();
  }

  /// Open [content], or close the bubble when one of its kind is already open.
  void toggle(AssistantBubbleContent content) {
    if (_content != null && _content.runtimeType == content.runtimeType) {
      hide();
    } else {
      show(content);
    }
  }
}

/// The bubble itself: one pale speech shell with a black outline and a comic
/// tail for every kind, media included. [tailX] is the head's x in the bubble's
/// own coordinates, so the tail points at the character's head.
class AssistantBubble extends StatelessWidget {
  final AssistantBubbleContent content;
  final double tailX;

  /// Called when an action inside the bubble (a single-select option or a media
  /// control button) should dismiss the bubble.
  final VoidCallback? onDismiss;

  const AssistantBubble({
    super.key,
    required this.content,
    required this.tailX,
    this.onDismiss,
  });

  @override
  Widget build(BuildContext context) {
    final content = this.content;
    final child = switch (content) {
      AssistantMediaBubble() => _MediaCard(
        media: content,
        onDismiss: onDismiss,
      ),
      AssistantDialogueBubble() => _Dialogue(text: content.text),
      AssistantOptionsBubble() => _Options(
        prompt: content.prompt,
        options: content.options,
        onDismiss: onDismiss,
      ),
    };
    return _SpeechBox(tailX: tailX, child: child);
  }
}

const Color _paper = Color(0xFFFFF9C9);
const Color _ink = Color(0xFF1A1A1A);

/// One label line in the options bubble; markers centre on it.
const double _optionLineHeight = 13 * 1.25;

/// The pale-yellow speech box with the black border and the tail that points
/// down at the character's head, as the reference letter draws it. The left edge
/// stays vertical and the outline is one continuous path, so the tail and the
/// box share a single stroke with no seam between them.
class _SpeechBox extends StatelessWidget {
  final Widget child;
  final double tailX;

  const _SpeechBox({required this.child, required this.tailX});

  @override
  Widget build(BuildContext context) {
    // The reveal highlight belongs to each control, never to the speech shell:
    // a glow around the whole bubble reads as a selected box, not as paper.
    // The bottom padding also reserves the tail lane, so content never reaches
    // the shell's bottom edge.
    return CustomPaint(
      painter: _BubblePainter(tailX: tailX),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12 + kAssistantTailLength),
        child: child,
      ),
    );
  }
}

class _BubblePainter extends CustomPainter {
  final double tailX;

  _BubblePainter({required this.tailX});

  @override
  void paint(Canvas canvas, Size size) {
    final boxHeight = size.height - kAssistantTailLength;
    final path = _bubblePath(size.width, boxHeight, tailX);
    canvas.drawPath(path, Paint()..color = _paper);
    canvas.drawPath(
      path,
      Paint()
        ..color = _ink
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.6
        ..strokeJoin = StrokeJoin.round,
    );
  }

  @override
  bool shouldRepaint(covariant _BubblePainter oldDelegate) =>
      oldDelegate.tailX != tailX;
}

/// One closed outline: a box with all four corners rounded and the comic tail
/// merged into its bottom edge. The tail's right edge is vertical and its left
/// edge slants, as the reference letter draws it, with the tip under [tailX].
Path _bubblePath(double width, double height, double tailX) {
  const radius = 8.0;
  final mouthLeft = tailX - 10;
  return Path()
    ..moveTo(0, radius)
    ..arcToPoint(const Offset(radius, 0), radius: const Radius.circular(radius))
    ..lineTo(width - radius, 0)
    ..arcToPoint(Offset(width, radius), radius: const Radius.circular(radius))
    ..lineTo(width, height - radius)
    ..arcToPoint(
      Offset(width - radius, height),
      radius: const Radius.circular(radius),
    )
    ..lineTo(tailX, height)
    ..lineTo(tailX, height + kAssistantTailLength)
    ..lineTo(mouthLeft, height)
    ..lineTo(radius, height)
    ..arcToPoint(Offset(0, height - radius), radius: const Radius.circular(radius))
    ..close();
}

class _Dialogue extends StatelessWidget {
  final String text;

  const _Dialogue({required this.text});

  @override
  Widget build(BuildContext context) {
    return Align(
      alignment: Alignment.topLeft,
      child: Text(
        text,
        maxLines: 5,
        overflow: TextOverflow.ellipsis,
        style: const TextStyle(color: _ink, fontSize: 13, height: 1.35),
      ),
    );
  }
}

class _Options extends StatelessWidget {
  final String prompt;
  final List<AssistantOption> options;
  final VoidCallback? onDismiss;

  const _Options({
    required this.prompt,
    required this.options,
    this.onDismiss,
  });

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          prompt,
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          style: const TextStyle(color: _ink, fontSize: 13, height: 1.3),
        ),
        const SizedBox(height: 8),
        for (final option in options)
          Padding(
            padding: EdgeInsets.only(bottom: option == options.last ? 0 : 7),
            child: _OptionRow(option: option, onDismiss: onDismiss),
          ),
      ],
    );
  }
}

class _OptionRow extends StatefulWidget {
  final AssistantOption option;
  final VoidCallback? onDismiss;

  const _OptionRow({required this.option, this.onDismiss});

  @override
  State<_OptionRow> createState() => _OptionRowState();
}

class _OptionRowState extends State<_OptionRow> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final option = widget.option;
    // The pointer lights the marker from anywhere on the row, label included.
    return MouseRegion(
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () {
          option.onChanged?.call(!option.selected);
          if (!option.checkbox) widget.onDismiss?.call();
        },
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            // Centre the marker on the label's first line, whatever its size.
            SizedBox(
              height: _optionLineHeight,
              child: Center(
                child: option.checkbox
                    ? _SquareMarker(checked: option.selected)
                    : _CrystalBallMarker(
                        selected: option.selected,
                        hovered: _hover,
                      ),
              ),
            ),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                option.label,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(color: _ink, fontSize: 13, height: 1.25),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The crystal ball: a lit glass sphere, as the reference letter draws it. No
/// ink rim: the body is a deep-blue gradient with a small white catch at the top
/// left and a large cyan catch at the bottom right, so it reads as transparent
/// glass rather than plastic. The whole row lights it under the pointer.
class _CrystalBallMarker extends StatefulWidget {
  final bool selected;
  final bool hovered;

  const _CrystalBallMarker({required this.selected, required this.hovered});

  @override
  State<_CrystalBallMarker> createState() => _CrystalBallMarkerState();
}

class _CrystalBallMarkerState extends State<_CrystalBallMarker> {
  bool _press = false;

  @override
  Widget build(BuildContext context) {
    final lit = widget.hovered || widget.selected;
    final top = _press
        ? const Color(0xFF224466)
        : lit
        ? const Color(0xFF66AACC)
        : const Color(0xFF336699);
    final body = _press
        ? const Color(0xFF002266)
        : lit
        ? const Color(0xFF0055BB)
        : const Color(0xFF003399);
    final mid = _press
        ? const Color(0xFF2222AA)
        : lit
        ? const Color(0xFF4444DD)
        : const Color(0xFF3333CC);
    final rim = _press
        ? const Color(0xFF001A33)
        : lit
        ? const Color(0xFF003366)
        : const Color(0xFF003366);
    final catchTop = _press
        ? const Color(0xFF2277AA)
        : lit
        ? const Color(0xFF66CCE8)
        : const Color(0xFF3399CC);
    final catchCore = _press
        ? const Color(0xFF33CCCC)
        : lit
        ? const Color(0xFFCCFFFF)
        : const Color(0xFF99FFFF);
    final catchEdge = _press
        ? const Color(0xFF0099CC)
        : lit
        ? const Color(0xFF66E8FF)
        : const Color(0xFF33CCCC);
    final glow = _press
        ? 0.12
        : widget.selected
        ? 0.7
        : widget.hovered
        ? 0.55
        : 0.25;
    // A Listener, not a GestureDetector: a tap recognizer here would win the
    // arena against the row's own tap and swallow every press on the ball.
    return Listener(
      onPointerDown: (_) => setState(() => _press = true),
      onPointerUp: (_) => setState(() => _press = false),
      onPointerCancel: (_) => setState(() => _press = false),
      child: Container(
        width: 12,
        height: 12,
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          boxShadow: [
            BoxShadow(
              color: const Color(0xFF6FA8FF).withValues(alpha: glow),
              blurRadius: 4,
              spreadRadius: 0,
            ),
          ],
        ),
        // The reference ball's rim is a grey lip at the top left and a white
        // crescent at the bottom right: two offset discs behind the glass body.
        child: Stack(
          children: [
            Align(
              alignment: const Alignment(0.3, 0.3),
              child: Container(
                width: 11.5,
                height: 11.5,
                decoration: const BoxDecoration(
                  shape: BoxShape.circle,
                  color: Color(0xFFFFFFFF),
                ),
              ),
            ),
            Align(
              alignment: const Alignment(-0.25, -0.25),
              child: Container(
                width: 11.5,
                height: 11.5,
                decoration: const BoxDecoration(
                  shape: BoxShape.circle,
                  color: Color(0xFF868686),
                ),
              ),
            ),
            Align(
              alignment: const Alignment(-0.05, -0.05),
              child: Container(
                width: 10.5,
                height: 10.5,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  gradient: RadialGradient(
                    center: const Alignment(-0.4, -0.45),
                    radius: 1.2,
                    colors: [top, body, mid, rim],
                    stops: const [0.0, 0.45, 0.72, 1.0],
                  ),
                ),
                child: Stack(
                  children: [
                    Align(
                      alignment: const Alignment(0.3, 0.4),
                      child: Container(
                        width: 6,
                        height: 5,
                        decoration: BoxDecoration(
                          borderRadius: BorderRadius.circular(3),
                          gradient: RadialGradient(
                            colors: [catchCore, catchEdge, const Color(0x0033CCCC)],
                            stops: const [0.0, 0.5, 1.0],
                          ),
                        ),
                      ),
                    ),
                    Align(
                      alignment: const Alignment(-0.35, -0.45),
                      child: Container(
                        width: 3,
                        height: 2.2,
                        decoration: BoxDecoration(
                          color: catchTop,
                          borderRadius: BorderRadius.circular(1.5),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The checkbox's square marker: a white box with the black border, ticked
/// when checked.
class _SquareMarker extends StatelessWidget {
  final bool checked;

  const _SquareMarker({required this.checked});

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 14,
      height: 14,
      decoration: BoxDecoration(
        color: const Color(0xFFFFFFFF),
        border: Border.all(color: _ink, width: 1.2),
        borderRadius: BorderRadius.circular(2),
      ),
      child: checked
          ? const Icon(Symbols.check, size: 11, color: _ink)
          : null,
    );
  }
}

/// The now-playing content inside the shared speech shell: cover at the left,
/// the title and artist, the position bar and the transport row at the right.
/// Text and accents read the Fluent theme so the card matches the app.
class _MediaCard extends StatelessWidget {
  final AssistantMediaBubble media;
  final VoidCallback? onDismiss;

  const _MediaCard({required this.media, this.onDismiss});

  @override
  Widget build(BuildContext context) {
    final status = context.watch<PlaybackStatusProvider>().playbackStatus;
    final title = status.title;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SizedBox(width: 108, child: _Cover(path: status.coverArtPath)),
        const SizedBox(width: 12),
        SizedBox(
          width: 168,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title ?? S.of(context).assistantNothingPlaying,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  color: _ink,
                  fontSize: 14,
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                status.artist ?? '',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(color: _ink, fontSize: 12),
              ),
              const Spacer(),
              Row(
                children: [
                  Expanded(
                    child: _PositionBar(fraction: status.progressPercentage),
                  ),
                  const SizedBox(width: 8),
                  Text(
                    _clock(status.progressSeconds),
                    style: const TextStyle(color: _ink, fontSize: 10),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              _TransportRow(
                status: status,
                media: media,
                onDismiss: onDismiss,
              ),
            ],
          ),
        ),
      ],
    );
  }
}

String _clock(double seconds) {
  final whole = seconds.floor();
  final minutes = whole ~/ 60;
  final rest = whole % 60;
  return '$minutes:${rest.toString().padLeft(2, '0')}';
}

class _Cover extends StatefulWidget {
  final String? path;

  const _Cover({required this.path});

  @override
  State<_Cover> createState() => _CoverState();
}

class _CoverState extends State<_Cover> {
  String? _local;
  int _generation = 0;

  @override
  void initState() {
    super.initState();
    _resolve();
  }

  @override
  void didUpdateWidget(covariant _Cover oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.path != widget.path) _resolve();
  }

  Future<void> _resolve() async {
    final generation = ++_generation;
    final path = widget.path;
    if (path == null || path.isEmpty) {
      if (mounted) setState(() => _local = null);
      return;
    }
    try {
      final local = await processCoverArtPath(path);
      if (mounted && generation == _generation) {
        setState(() => _local = local);
      }
    } on Object catch (error) {
      warn$('Could not load the assistant cover art: $error');
      if (mounted && generation == _generation) {
        setState(() => _local = null);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final local = _local;
    if (local == null) {
      return const ColoredBox(color: Color(0xFFE4DFD2));
    }
    return Image.file(
      File(local),
      fit: BoxFit.cover,
      errorBuilder: (_, _, _) => const ColoredBox(color: Color(0xFFE4DFD2)),
    );
  }
}

class _PositionBar extends StatelessWidget {
  final double fraction;

  const _PositionBar({required this.fraction});

  @override
  Widget build(BuildContext context) {
    // The paper is always pale, so the bar reads in ink and the reference's
    // red progress, never in theme tokens that turn light in dark mode.
    return SizedBox(
      height: 3,
      child: Stack(
        children: [
          Container(color: _ink.withValues(alpha: 0.18)),
          FractionallySizedBox(
            widthFactor: fraction.clamp(0.0, 1.0),
            child: Container(color: const Color(0xFFC4483D)),
          ),
        ],
      ),
    );
  }
}

class _TransportRow extends StatelessWidget {
  final PlaybackStatusState status;
  final AssistantMediaBubble media;
  final VoidCallback? onDismiss;

  const _TransportRow({
    required this.status,
    required this.media,
    this.onDismiss,
  });

  @override
  Widget build(BuildContext context) {
    final mode = status.playbackMode;
    final playing = status.state == PlaybackState.playing;
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceBetween,
      children: [
        _CardButton(
          icon: mode == null ? Symbols.repeat : modeToIcon(mode),
          onPressed: mode == null
              ? null
              : () => (media.onMode ?? playMode)(nextMode(mode)),
          onDismiss: onDismiss,
        ),
        _CardButton(
          icon: Symbols.skip_previous,
          onPressed: media.onPrevious ?? playPrevious,
          onDismiss: onDismiss,
        ),
        _CardButton(
          icon: playing ? Symbols.pause : Symbols.play_arrow,
          onPressed: media.onPlayPause ?? (playing ? playPause : playPlay),
          onDismiss: onDismiss,
        ),
        _CardButton(
          icon: Symbols.skip_next,
          onPressed: media.onNext ?? playNext,
          onDismiss: onDismiss,
        ),
        AssistantLikeButton(
          item: context.watch<PlaybackStatusProvider>().playingItem,
          onDismiss: onDismiss,
        ),
      ],
    );
  }
}

/// A transport control wearing the app's reveal highlight, so the media bubble
/// answers the pointer the way the main window's controls do.
class _CardButton extends StatefulWidget {
  final IconData icon;
  final void Function()? onPressed;
  final VoidCallback? onDismiss;
  final double size;
  final double fill;

  const _CardButton({
    required this.icon,
    required this.onPressed,
    this.onDismiss,
    this.size = 16,
    this.fill = 0,
  });

  @override
  State<_CardButton> createState() => _CardButtonState();
}

class _CardButtonState extends State<_CardButton> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    return MouseRegion(
      onEnter: (_) => setState(() => _hover = true),
      onExit: (_) => setState(() => _hover = false),
      cursor: widget.onPressed == null
          ? SystemMouseCursors.basic
          : SystemMouseCursors.click,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onPressed == null
            ? null
            : () {
                widget.onPressed!();
                widget.onDismiss?.call();
              },
        child: AxReveal0(
          child: Padding(
            padding: const EdgeInsets.all(3),
            child: Icon(
              widget.icon,
              size: widget.size,
              fill: widget.fill,
              color: _hover ? _ink : const Color(0xFF333333),
            ),
          ),
        ),
      ),
    );
  }
}

/// The card's heart: it reads the item's like and writes its toggle, without
/// the main window's capability providers. The injected readers stand in for
/// rinf's in tests.
class AssistantLikeButton extends StatefulWidget {
  final PlayingItem? item;
  final Future<bool> Function(PlayingItem item)? fetchLiked;
  final Future<bool> Function(PlayingItem item, bool liked)? writeLiked;
  final VoidCallback? onDismiss;

  const AssistantLikeButton({
    super.key,
    required this.item,
    this.fetchLiked,
    this.writeLiked,
    this.onDismiss,
  });

  @override
  State<AssistantLikeButton> createState() => _AssistantLikeButtonState();
}

class _AssistantLikeButtonState extends State<AssistantLikeButton> {
  bool _liked = false;
  int _generation = 0;

  @override
  void initState() {
    super.initState();
    _fetch();
  }

  @override
  void didUpdateWidget(covariant AssistantLikeButton oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.item != widget.item) {
      _liked = false;
      _fetch();
    }
  }

  Future<void> _fetch() async {
    final generation = ++_generation;
    final item = widget.item;
    if (item == null || item.independentFile != null) return;
    try {
      final liked = await (widget.fetchLiked?.call(item) ?? getLiked(item));
      if (mounted && generation == _generation) {
        setState(() => _liked = liked);
      }
    } on Object catch (error) {
      warn$('Could not read the like of the assistant track: $error');
    }
  }

  Future<void> _toggle() async {
    final generation = ++_generation;
    final item = widget.item;
    if (item == null || item.independentFile != null) return;
    try {
      final liked = await (widget.writeLiked?.call(item, !_liked) ??
          setLiked(item, !_liked));
      if (mounted && generation == _generation) {
        setState(() => _liked = liked);
      }
    } on Object catch (error) {
      warn$('Could not set the like of the assistant track: $error');
    }
  }

  @override
  Widget build(BuildContext context) {
    return _CardButton(
      icon: Symbols.favorite,
      // The heart glyph fills more of its box than the transport glyphs, so a
      // smaller nominal size keeps it the same visual height as its neighbours.
      size: 14,
      fill: _liked ? 1 : 0,
      onPressed: widget.item == null ? null : () => unawaited(_toggle()),
      onDismiss: widget.onDismiss,
    );
  }
}