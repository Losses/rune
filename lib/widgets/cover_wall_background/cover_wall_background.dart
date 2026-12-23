import 'dart:async';
import 'dart:io' show Platform;
import 'dart:math' show min;

import '../../utils/api/request_failure.dart';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/rune_log.dart';
import '../../utils/query_list.dart';
import '../../utils/settings_manager.dart';
import '../../utils/nearest_power_of_two.dart';
import '../../utils/load_and_resize_image.dart';
import '../../utils/api/query_mix_tracks.dart';
import '../../constants/configurations.dart';

import 'utils/generate_tiles_of_size.dart';
import 'utils/calculate_cover_wall_size.dart';
import 'utils/cover_wall_background_painter.dart';
import 'utils/random_grid_placement.dart';
import 'constants/max_random_grid_config_size.dart';

const coverCount = '40';

/// How many covers are decoded at once. Decoding all 40-160 at once stalls
/// the frame thread on that many concurrent file reads and decodes.
const maxConcurrentDecodes = 4;

/// Upper bound for one cover's decode size. The largest tile on the wall is
/// [maxRandomGridConfigSize] grid cells wide, so this only trims decodes on
/// very large or high-DPR walls, where the extra pixels are never visible.
final int maxDecodeSize = (Platform.isAndroid || Platform.isIOS) ? 256 : 512;

/// Decoded covers are published in one setState per this many images, or
/// per [flushInterval], plus a final setState when every load has settled —
/// not one rebuild per image.
const flushBatchSize = 8;
const flushInterval = Duration(milliseconds: 100);

class CoverWallBackground extends StatefulWidget {
  final int seed;
  final int gap;
  @visibleForTesting
  final Future<List<String>> Function()? loadPaths;
  @visibleForTesting
  final Future<ui.Image> Function(String, int)? loadImage;

  const CoverWallBackground({
    super.key,
    required this.seed,
    required this.gap,
    this.loadPaths,
    this.loadImage,
  });

  @override
  State<CoverWallBackground> createState() => _CoverWallBackgroundState();
}

class _CoverWallBackgroundState extends State<CoverWallBackground> {
  Set<String> paths = {};
  List<ui.Image?> images = [];
  int size = 0;
  late double pixelRatio;
  int _loadGeneration = 0;
  // The working copy the loads write into; it becomes [images] at a flush.
  List<ui.Image?> _working = [];
  // Decoded by the current generation but not yet shown, and replaced
  // images still shown until the next flush disposes them.
  final List<ui.Image> _unflushed = [];
  final Set<ui.Image> _retired = {};
  Timer? _flushTimer;

  List<List<RandomGridPlacement>>? _cachedGrid;
  BoxConstraints? _cachedGridConstraints;
  int? _cachedGridPathCount;
  int? _cachedGridSeed;
  int? _cachedGridSize;

  @override
  void initState() {
    super.initState();
    loadCoverList();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    pixelRatio = MediaQuery.devicePixelRatioOf(context);
  }

  @override
  void didUpdateWidget(CoverWallBackground oldWidget) {
    super.didUpdateWidget(oldWidget);
    _loadAllImages();
  }

  @override
  void dispose() {
    _flushTimer?.cancel();
    final owned = <ui.Image>{
      ...images.whereType<ui.Image>(),
      ..._unflushed,
      ..._retired,
    };
    for (final image in owned) {
      image.dispose();
    }
    super.dispose();
  }

  loadCoverList() async {
    final List<String> coverPaths;
    try {
      if (widget.loadPaths != null) {
        coverPaths = await widget.loadPaths!();
      } else {
        final String count =
            await SettingsManager().getValue<String?>(
              kRandomCoverWallCountKey,
            ) ??
            coverCount;
        final queryResult = await queryMixTracks(
          QueryList([
            ("lib::random", count.toString()),
            ("filter::with_cover_art", "true"),
          ]),
          0,
          int.parse(count),
        );
        coverPaths = queryResult.map((x) => x.coverArtPath).toList();
      }
    } on RequestFailure {
      return;
    }
    if (!mounted) return;

    setState(() {
      paths = coverPaths.toSet();
      images = List.filled(paths.length, null);
    });

    _loadAllImages();
  }

  /// The decode size for the wall under [constraints]: the largest tile is
  /// [maxRandomGridConfigSize] grid cells wide, capped at [maxDecodeSize].
  int _decodeSizeFor(BoxConstraints constraints) => min(
        nearestPowerOfTwo(
          calculateCoverWallGridSize(constraints).ceil() *
              maxRandomGridConfigSize *
              pixelRatio.ceil(),
        ),
        maxDecodeSize,
      );

  void _loadAllImages() {
    if (paths.isEmpty || !context.mounted) return;

    // We need BoxConstraints for this calculation
    final box = context.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize) return;

    final nextSize = _decodeSizeFor(
      BoxConstraints(
        maxWidth: box.size.width,
        maxHeight: box.size.height,
      ),
    );

    if (size == nextSize) return;

    // Publish whatever the previous generation decoded but never flushed,
    // so its retired images are disposed before the new working copy
    // references the same slots again.
    _flush(_loadGeneration);

    size = nextSize;
    final generation = ++_loadGeneration;

    final pathsList = paths.toList();
    _working = List<ui.Image?>.generate(
      pathsList.length,
      (i) => i < images.length ? images[i] : null,
    );

    var nextIndex = 0;

    Future<void> loadOne(int i) async {
      final path = pathsList[i];
      try {
        final ui.Image image;
        if (widget.loadImage != null) {
          image = await widget.loadImage!(path, nextSize);
        } else {
          image = await loadAndResizeImage(path, nextSize);
        }
        if (!mounted || generation != _loadGeneration) {
          image.dispose();
          return;
        }
        final previous = _working[i];
        _working[i] = image;
        _unflushed.add(image);
        if (previous != null) _retired.add(previous);
        if (_unflushed.length >= flushBatchSize) {
          _flush(generation);
        } else {
          _scheduleFlush(generation);
        }
      } catch (error) {
        error$('Error loading image: $error');
      }
    }

    // A small pool of workers keeps at most [maxConcurrentDecodes] covers
    // decoding at once instead of all of them.
    Future<void> worker() async {
      while (nextIndex < pathsList.length &&
          mounted &&
          generation == _loadGeneration) {
        final i = nextIndex;
        nextIndex += 1;
        await loadOne(i);
      }
    }

    final workers = List<Future<void>>.generate(
      min(maxConcurrentDecodes, pathsList.length),
      (_) => worker(),
    );
    unawaited(Future.wait(workers).then((_) => _flush(generation)));
  }

  void _scheduleFlush(int generation) {
    if (_flushTimer?.isActive ?? false) return;
    _flushTimer = Timer(flushInterval, () => _flush(generation));
  }

  /// Publishes the decoded covers in a single setState, then disposes the
  /// images they replaced. After setState the widget rebuilds before it
  /// paints again, so the retired images are safe to dispose here.
  void _flush(int generation) {
    _flushTimer?.cancel();
    _flushTimer = null;
    if (!mounted || generation != _loadGeneration) return;
    if (_unflushed.isEmpty && _retired.isEmpty) return;
    final retired = List.of(_retired);
    _retired.clear();
    _unflushed.clear();
    setState(() {
      images = List.of(_working);
    });
    for (final image in retired) {
      image.dispose();
    }
  }

  @override
  Widget build(BuildContext context) {
    if (paths.isEmpty) {
      return Container();
    }

    return LayoutBuilder(
      builder: (context, constraints) {
        final requiredSize = _decodeSizeFor(constraints);
        if (requiredSize != size) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted) _loadAllImages();
          });
        }
        final List<List<RandomGridPlacement>> grid;
        if (_cachedGrid != null &&
            _cachedGridConstraints == constraints &&
            _cachedGridPathCount == paths.length &&
            _cachedGridSeed == widget.seed &&
            _cachedGridSize == size) {
          grid = _cachedGrid!;
        } else {
          grid = generateTilesOfSize(
            constraints,
            paths.length,
            widget.seed,
            size,
          );
          _cachedGrid = grid;
          _cachedGridConstraints = constraints;
          _cachedGridPathCount = paths.length;
          _cachedGridSeed = widget.seed;
          _cachedGridSize = size;
        }
        final gridSize = calculateCoverWallGridSize(constraints);

        return CustomPaint(
          painter: CoverWallBackgroundPainter(
            gridSize: gridSize.ceil(),
            gap: widget.gap,
            images: images,
            grid: grid,
          ),
        );
      },
    );
  }
}
