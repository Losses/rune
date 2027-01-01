import 'dart:io';
import 'dart:math' show min;

import 'package:fluent_ui/fluent_ui.dart';

import '../../utils/nearest_power_of_two.dart';
import '../../utils/process_cover_art_path.dart';
import '../../widgets/tile/fancy_cover.dart';

/// Upper bound for the fallback decode size used when no [CoverArt.size] is
/// given. Cover art files can be 6356x6295 (~152 MB RGBA), and Image.file
/// decodes the full file when no cache dimension is set.
const int maxFallbackDecodeSize = 1024;

/// Selects [FilterQuality.low] when the decoded cover image is not downscaled
/// (`cachedSize <= physicalSize`, where mipmap LOD is 0.0 so bilinear sampling
/// matches trilinear sampling without GPU mipmap generation or sampling).
FilterQuality selectCoverArtFilterQuality({
  required int cachedSize,
  required int? physicalSize,
}) {
  if (physicalSize != null && cachedSize <= physicalSize) {
    return FilterQuality.low;
  }
  return FilterQuality.medium;
}

class EmptyCoverArt extends StatelessWidget {
  final double? size;
  final int index;

  const EmptyCoverArt({
    super.key,
    this.size,
    required this.index,
  });

  @override
  Widget build(BuildContext context) {
    final accentColor = FluentTheme.of(context).accentColor;

    final colors = [
      accentColor.dark,
      accentColor.darker,
      accentColor.darkest,
      accentColor.normal,
      accentColor.light,
      accentColor.lighter,
      accentColor.lightest
    ];

    final colorIndex = index % colors.length;

    return Container(
      width: size,
      height: size,
      color: colors[colorIndex],
    );
  }
}

class CoverArt extends StatefulWidget {
  final String? path;
  final (String, String, String)? hint;
  final double? size;
  final int hash;

  const CoverArt({
    super.key,
    required this.path,
    this.size,
    this.hint,
    this.hash = 0,
  });

  @override
  State<CoverArt> createState() => _CoverArtState();
}

class _CoverArtState extends State<CoverArt> {
  Future<String>? _processedPathFuture;
  File? _localFile;

  bool _isRemotePath(String path) {
    return path.startsWith('http://') || path.startsWith('https://');
  }

  @override
  void initState() {
    super.initState();
    _processPath();
  }

  @override
  void didUpdateWidget(CoverArt oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.path != widget.path) {
      _processPath();
    }
  }

  void _processPath() {
    final path = widget.path;
    if (path != null && path.isNotEmpty) {
      if (_isRemotePath(path)) {
        _processedPathFuture = processCoverArtPath(path);
        _localFile = null;
      } else {
        _processedPathFuture = null;
        _localFile = File(path);
      }
    } else {
      _processedPathFuture = null;
      _localFile = null;
    }
  }

  Widget _buildFallback() {
    final size = widget.size ?? double.infinity;
    return widget.hint == null
        ? EmptyCoverArt(size: size, index: widget.hash)
        : FancyCover(size: size, texts: widget.hint!);
  }

  @override
  Widget build(BuildContext context) {
    final pixelRatio = MediaQuery.devicePixelRatioOf(context);

    // cacheHeight alone bounds the decode while keeping the aspect ratio:
    // setting both cacheWidth and cacheHeight would stretch the image to
    // exactly those dimensions. Without any bound (size == null), Image.file
    // decodes the full-resolution file, so fall back to a bounded size.
    final logicalSize = widget.size;
    final int? physicalSize;
    final int cachedSize;
    if (logicalSize != null && logicalSize.isFinite) {
      physicalSize = (logicalSize * pixelRatio).floor();
      cachedSize = min(
        nearestPowerOfTwo(physicalSize),
        maxFallbackDecodeSize,
      );
    } else {
      physicalSize = null;
      cachedSize = min(
        nearestPowerOfTwo((256 * pixelRatio).ceil()),
        maxFallbackDecodeSize,
      );
    }
    final filterQuality = selectCoverArtFilterQuality(
      cachedSize: cachedSize,
      physicalSize: physicalSize,
    );

    final path = widget.path;
    if (path == null || path.isEmpty) {
      return _buildFallback();
    }

    // Local paths need no remote fetch: render Image.file synchronously to
    // avoid a 1-frame EmptyCoverArt flash through FutureBuilder.
    final localFile = _localFile;
    if (localFile != null) {
      return Image.file(
        localFile,
        width: widget.size ?? double.infinity,
        height: widget.size ?? double.infinity,
        fit: BoxFit.cover,
        cacheHeight: cachedSize,
        filterQuality: filterQuality,
        gaplessPlayback: true,
        errorBuilder: (_, _, _) => _buildFallback(),
      );
    }

    return FutureBuilder<String>(
      future: _processedPathFuture,
      builder: (context, snapshot) {
        if (snapshot.connectionState == ConnectionState.waiting) {
          return EmptyCoverArt(
            size: widget.size ?? double.infinity,
            index: widget.hash,
          );
        }

        if (snapshot.hasError || !snapshot.hasData) {
          return _buildFallback();
        }

        final processedPath = snapshot.data!;

        // Use a standard Image.file widget for the processed path
        return Image.file(
          File(processedPath),
          width: widget.size ?? double.infinity,
          height: widget.size ?? double.infinity,
          fit: BoxFit.cover,
          cacheHeight: cachedSize,
          filterQuality: filterQuality,
          gaplessPlayback: true,
          errorBuilder: (_, _, _) => _buildFallback(),
        );
      },
    );
  }
}
