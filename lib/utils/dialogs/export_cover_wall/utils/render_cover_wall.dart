import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../../widgets/cover_wall_background/utils/generate_tiles_of_size.dart';
import '../../../../widgets/cover_wall_background/utils/calculate_cover_wall_size.dart';
import '../../../../widgets/cover_wall_background/utils/cover_wall_background_painter.dart';
import '../../../../widgets/cover_wall_background/constants/max_random_grid_config_size.dart';

import '../../../query_list.dart';
import '../../../empty_blank_image.dart';
import '../../../load_and_resize_image.dart';
import '../../../api/query_mix_tracks.dart';

Future<ui.Image> loadImageFromAsset(String assetPath) async {
  final ByteData data = await rootBundle.load(assetPath);
  final Uint8List bytes = data.buffer.asUint8List();
  final codec = await ui.instantiateImageCodec(bytes);
  final frame = await codec.getNextFrame();
  return frame.image;
}

Future<ui.Image> emptyImage = (() async {
  final emptyCodec = await ui.instantiateImageCodecFromBuffer(
    await ui.ImmutableBuffer.fromUint8List(emptyBlankImage),
  );

  final frame = await emptyCodec.getNextFrame();
  return frame.image;
})();

/// Returns null when the selected tracks have no cover art to export.
Future<ui.Image?> renderCoverWall(
  List<(String, String)> queries,
  Size size,
  Color background,
  bool frame,
  Color watermarkColor,
  void Function(double) onProgress,
) async {
  final newItems = await queryMixTracks(
    QueryList([...queries, ('filter::with_cover_art', 'true')]),
    0,
    999,
  );

  final paths = {
    for (final item in newItems)
      if (item.coverArtPath.isNotEmpty) item.coverArtPath,
  }.toList();
  if (paths.isEmpty) return null;

  final sizeDefinition = BoxConstraints(
    maxWidth: size.width,
    maxHeight: size.height,
  );
  final gridSize = calculateCoverWallGridSize(sizeDefinition).ceil();
  const gap = 4;
  final grid = generateTilesOfSize(
    sizeDefinition,
    paths.length,
    DateTime.now().millisecondsSinceEpoch,
    gridSize.ceil(),
  );

  final sharedEmptyImage = await emptyImage;
  final images = await Future.wait(
    paths
        .asMap()
        .map(
          (i, path) => MapEntry(
            i,
            grid[i].isEmpty
                ? Future.value(sharedEmptyImage)
                : loadAndResizeImage(
                    path,
                    gridSize.ceil() * maxRandomGridConfigSize,
                  ),
          ),
        )
        .values
        .toList(),
  );

  ui.Image? watermark;
  try {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    final backgroundPaint = Paint()
      ..color = background
      ..style = PaintingStyle.fill;

    canvas.drawRect(
      Rect.fromLTWH(0, 0, size.width, size.height),
      backgroundPaint,
    );

    final painter = CoverWallBackgroundPainter(
      grid: grid,
      gridSize: gridSize,
      gap: gap,
      images: images,
    );

    painter.paint(canvas, size);

    if (frame) {
      const strokeSize = 16.0;
      const bottomSize = 100.0;

      final borderPaint = Paint()
        ..color = background
        ..style = PaintingStyle.stroke;

      borderPaint.strokeWidth = strokeSize;

      final path = Path();

      path.moveTo(0, strokeSize / 2);
      path.lineTo(size.width, strokeSize / 2);
      canvas.drawPath(path, borderPaint);

      path.reset();
      path.moveTo(size.width - strokeSize / 2, strokeSize);
      path.lineTo(size.width - strokeSize / 2, size.height - bottomSize / 2);
      canvas.drawPath(path, borderPaint);

      path.reset();
      path.moveTo(strokeSize / 2, strokeSize);
      path.lineTo(strokeSize / 2, size.height - bottomSize / 2);
      canvas.drawPath(path, borderPaint);

      borderPaint.strokeWidth = bottomSize;

      path.reset();
      path.moveTo(0, size.height - bottomSize / 2);
      path.lineTo(size.width, size.height - bottomSize / 2);
      canvas.drawPath(path, borderPaint);

      final watermarkPaint = Paint()
        ..colorFilter = ColorFilter.mode(watermarkColor, BlendMode.srcATop);

      final position = Offset(0, (size.height - 100));

      watermark = await loadImageFromAsset('assets/watermark.png');

      canvas.drawImage(watermark, position, watermarkPaint);
    }

    return await recorder.endRecording().toImage(
      size.width.floor(),
      size.height.floor(),
    );
  } finally {
    for (final image in images) {
      if (!identical(image, sharedEmptyImage)) {
        image.dispose();
      }
    }
    watermark?.dispose();
  }
}
