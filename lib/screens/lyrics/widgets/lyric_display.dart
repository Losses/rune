import 'dart:async';

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/foundation.dart' as foundation;
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:rune_gl_texture/rune_gl_texture.dart';
import 'package:scrollable_positioned_list/scrollable_positioned_list.dart';

import '../../../bindings/bindings.dart';
import '../../../providers/request_capabilities.dart';
import '../../../providers/responsive_providers.dart';
import '../../../widgets/cover_wall_background/unified_cover_wall_gl_surface.dart';

import 'lyric_line.dart';
import 'gradient_mask.dart';
import 'lyrics_backdrop.dart';
import 'native_lyrics_surface.dart';

class LyricsDisplay extends StatefulWidget {
  final List<LyricContentLine> lyrics;
  final int currentTimeMilliseconds;
  final List<int> activeLines;
  final foundation.ValueListenable<double> interpolatedTime;

  /// Optional override to enable or disable the native OpenGL lyrics surface
  /// in tests. When `null`, defaults to [isNativeLyricsSupportedByPlatform].
  @foundation.visibleForTesting
  final bool? enableNativeGl;

  /// Optional factory override for creating [RuneGlTextureController] in tests.
  @foundation.visibleForTesting
  final RuneGlTextureController Function()? glControllerFactory;

  /// Optional shared unified GL surface handle. When omitted, [LyricsDisplay]
  /// automatically reads [UnifiedCoverWallGlScope.maybeOf].
  final UnifiedCoverWallGlHandle? externalGlHandle;

  const LyricsDisplay({
    super.key,
    required this.lyrics,
    required this.currentTimeMilliseconds,
    required this.activeLines,
    required this.interpolatedTime,
    this.enableNativeGl,
    this.glControllerFactory,
    this.externalGlHandle,
  });

  @override
  State<LyricsDisplay> createState() => _LyricsDisplayState();
}

class _LyricsDisplayState extends State<LyricsDisplay> {
  final ItemScrollController _itemScrollController = ItemScrollController();
  final ScrollOffsetController _scrollOffsetController =
      ScrollOffsetController();
  final ItemPositionsListener _itemPositionsListener =
      ItemPositionsListener.create();
  final GlobalKey _viewportKey = GlobalKey();
  BoxConstraints? _lastConstraints;
  late bool _plain = _hasOnlyUntimedLines();

  bool _hasOnlyUntimedLines() =>
      widget.lyrics.isNotEmpty &&
      widget.lyrics.every((line) => line.startTime == 0 && line.endTime == 0);

  // Lines (indices into `lyrics`) the view is currently centred on.
  List<int> _targetLines = [];
  Set<int> _activeLinesSet = const {};

  // Set while the view still has to be placed without animation (first
  // layout, size changes). It is consumed once the list reports positions.
  bool _snapPending = true;

  // The scroll offset the item positions were measured at. The list does not
  // report new positions after every jump, so they can be older than the
  // current offset.
  double? _measuredScrollOffset;

  RuneGlTextureController? _nativeController;
  int? _nativeTextureId;
  bool _nativeInitializing = false;
  bool _nativeInitFailed = false;

  // A scene has a native surface of its own: a second one over it would double
  // the work of the GPU.
  bool _overScene = false;
  bool _wasOverScene = false;

  bool get _nativeGlEnabled =>
      !_overScene &&
      (widget.enableNativeGl ?? isNativeLyricsSupportedByPlatform);

  @override
  void initState() {
    super.initState();
    _activeLinesSet = widget.activeLines.toSet();
    _targetLines = _computeTargetLines();
    _itemPositionsListener.itemPositions.addListener(_offsetListener);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final overScene = LyricsSceneScope.showingOf(context);
    if (overScene == _overScene) return;
    _overScene = overScene;
    _wasOverScene = true;
    _snapPending = true;
    if (overScene) _dropNativeController();
  }

  void _dropNativeController() {
    final controller = _nativeController;
    _nativeController = null;
    _nativeTextureId = null;
    _nativeInitializing = false;
    if (controller != null) {
      unawaited(controller.dispose().catchError((Object _) {}));
    }
  }

  @override
  void dispose() {
    _itemPositionsListener.itemPositions.removeListener(_offsetListener);
    _dropNativeController();
    super.dispose();
  }

  void _maybeInitNativeGl(double width, double height, double dpr) {
    if (!_nativeGlEnabled ||
        _nativeInitFailed ||
        _nativeInitializing ||
        _nativeTextureId != null) {
      return;
    }
    final physW = clampRuneGlDimension((width * dpr).round());
    final physH = clampRuneGlDimension((height * dpr).round());
    if (physW < 2 || physH < 2) return;

    _nativeInitializing = true;
    final controller =
        (widget.glControllerFactory ?? RuneGlTextureController.new)();
    _nativeController = controller;
    unawaited(_initNativeController(controller, physW, physH));
  }

  Future<void> _initNativeController(
    RuneGlTextureController controller,
    int physW,
    int physH,
  ) async {
    try {
      final id = await controller.create(
        width: physW,
        height: physH,
        shaderDir: '',
        assetDir: '',
        sceneId: 'lyrics',
      );
      await controller.setScene('lyrics');
      if (!mounted || controller.isDisposed || !identical(_nativeController, controller)) {
        await controller.dispose().catchError((Object _) {});
        return;
      }
      setState(() {
        _nativeTextureId = id;
        _nativeInitializing = false;
        _snapPending = true;
      });
    } on MissingPluginException {
      _handleNativeInitFailure(controller);
    } on PlatformException {
      _handleNativeInitFailure(controller);
    } catch (_) {
      _handleNativeInitFailure(controller);
    }
  }

  void _handleNativeInitFailure(RuneGlTextureController controller) {
    if (identical(_nativeController, controller)) {
      _nativeController = null;
    }
    unawaited(controller.dispose().catchError((Object _) {}));
    if (!mounted) return;
    setState(() {
      _nativeTextureId = null;
      _nativeInitializing = false;
      _nativeInitFailed = true;
    });
  }

  @override
  void didUpdateWidget(LyricsDisplay oldWidget) {
    super.didUpdateWidget(oldWidget);

    if (!identical(oldWidget.activeLines, widget.activeLines) &&
        !foundation.listEquals(oldWidget.activeLines, widget.activeLines)) {
      _activeLinesSet = widget.activeLines.toSet();
    }

    final lyricsChanged = !identical(oldWidget.lyrics, widget.lyrics);
    if (lyricsChanged) _plain = _hasOnlyUntimedLines();
    final targetLines = _computeTargetLines();

    // Nothing active and nothing upcoming (after the last line): stay put.
    // Lines of other lyrics are no place to stay, though.
    if (targetLines.isEmpty) {
      if (lyricsChanged) _targetLines = const [];
      return;
    }

    if (lyricsChanged || !foundation.listEquals(_targetLines, targetLines)) {
      _targetLines = targetLines;
      _scheduleScroll();
    }
  }

  /// The lines to centre: the active ones, or, when nothing is active, the
  /// next upcoming line (the first line before the song starts, the next line
  /// in a gap). Empty after the last line.
  List<int> _computeTargetLines() {
    if (_plain) return const [];
    if (widget.activeLines.isNotEmpty) return widget.activeLines;

    final cT = widget.currentTimeMilliseconds;
    for (final (index, line) in widget.lyrics.indexed) {
      if (line.startTime > cT) return [index];
    }
    return const [];
  }

  void _scheduleScroll() {
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _scrollToTargetLines(animate: true);
    });
  }

  void _offsetListener() {
    final scrollController = _itemScrollController.scrollController;
    if (scrollController != null && scrollController.hasClients) {
      _measuredScrollOffset = scrollController.offset;
    }

    if (!_snapPending || !mounted) return;
    if (_itemPositionsListener.itemPositions.value.isEmpty) return;

    if (_scrollToTargetLines(animate: false)) {
      _snapPending = false;
    }
  }

  /// Centres the target lines in the viewport. Returns true when the exact
  /// position could be applied from measured item positions.
  bool _scrollToTargetLines({required bool animate}) {
    if (_targetLines.isEmpty || !_itemScrollController.isAttached) {
      return false;
    }

    final scrollController = _itemScrollController.scrollController;
    if (scrollController == null || !scrollController.hasClients) {
      return false;
    }

    // Item 0 of the list is padding, so line `i` is list item `i + 1`.
    final visible = {
      for (final item in _itemPositionsListener.itemPositions.value)
        item.index: item,
    };

    final allVisible = _targetLines.every((i) => visible.containsKey(i + 1));

    if (!allVisible) {
      // Far away: only fresh positions are reliable, so jump by index.
      final index = _centreIndex();
      if (animate) {
        _itemScrollController
            .scrollTo(
              index: index,
              duration: const Duration(milliseconds: 300),
              curve: Curves.easeInOut,
              viewportAlignment: 0.5,
              edgeAlignment: 0.5,
            )
            .ignore();
      } else {
        // Leading edge at the middle; refined once the line is measured.
        _itemScrollController.jumpTo(index: index, alignment: 0.5);
      }
      return false;
    }

    // `offset` is the item's top-left relative to the viewport, as it was at
    // `_measuredScrollOffset`.
    double totalCentre = 0;
    for (final i in _targetLines) {
      final item = visible[i + 1]!;
      totalCentre += item.offset.dy + item.itemSize / 2;
    }

    final position = scrollController.position;
    final averageCentre = totalCentre / _targetLines.length;
    final scrollOffset =
        (_measuredScrollOffset ?? scrollController.offset) +
            (averageCentre - position.viewportDimension / 2);
    final clamped = scrollOffset.clamp(0.0, position.maxScrollExtent);

    if (animate) {
      scrollController.animateTo(
        clamped,
        duration: const Duration(milliseconds: 300),
        curve: Curves.easeInOut,
      );
    } else {
      scrollController.jumpTo(clamped);
    }
    return true;
  }

  /// The list item in the middle of the target lines.
  int _centreIndex() {
    final average = _targetLines.reduce((a, b) => a + b) / _targetLines.length;
    return average.round() + 1;
  }

  Widget _buildLyricsList(
    BoxConstraints constraints,
    bool isMini,
    RequestCapability seekCapability,
    double sectionFontSize,
  ) {
    if (_lastConstraints != constraints) {
      _lastConstraints = constraints;
      _snapPending = true;
    }

    final double paddingSize =
        (isMini ? constraints.maxWidth : constraints.maxHeight) / 2;

    final list = ScrollConfiguration(
      behavior: ScrollConfiguration.of(context).copyWith(scrollbars: false),
      child: ScrollablePositionedList.builder(
        physics: _plain ? null : const NeverScrollableScrollPhysics(),
        itemScrollController: _itemScrollController,
        itemPositionsListener: _itemPositionsListener,
        scrollOffsetController: _scrollOffsetController,
        initialScrollIndex:
            _targetLines.isEmpty ? 0 : _centreIndex(),
        initialAlignment: _targetLines.isEmpty ? 0 : 0.5,
        itemCount: widget.lyrics.length + 2,
        itemBuilder: (context, index) {
          if (index == 0 || index == widget.lyrics.length + 1) {
            return SizedBox(height: paddingSize);
          }

          final actualIndex = index - 1;
          final line = widget.lyrics[actualIndex];
          final eT = line.endTime;
          final sT = line.startTime;
          final cT = widget.currentTimeMilliseconds;
          final isActive = _activeLinesSet.contains(actualIndex);
          final isPassed = eT <= cT;
          final sectionStart =
              line.sections.isEmpty ? 0 : line.sections.first.startTime;
          final sectionEnd =
              line.sections.isEmpty ? sectionStart : line.sections.last.endTime;
          final targetBlur = LyricLine.calculateTargetBlur(
            isActive: isActive,
            isPassed: isPassed,
            startTime: sectionStart,
            endTime: sectionEnd,
            currentTimeMilliseconds: cT,
          );

          return ViewportGradientMaskItem(
            child: LyricLine(
              key: ValueKey(actualIndex),
              sections: line.sections,
              currentTimeMilliseconds: cT,
              interpolatedTime: widget.interpolatedTime,
              isActive: isActive,
              isPassed: isPassed,
              isStatic: eT + 500 < cT || sT - 500 > cT,
              seekCapability: seekCapability,
              sectionFontSize: sectionFontSize,
              targetBlur: targetBlur,
            ),
          );
        },
      ),
    );
    if (!_plain) return list;

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.end): () =>
            _itemScrollController.jumpTo(
              index: widget.lyrics.length,
              alignment: 0.5,
            ),
      },
      child: Actions(
        actions: {
          ScrollIntent: CallbackAction<ScrollIntent>(
            onInvoke: (intent) {
              // The positioned list owns its controller, so direct Flutter's
              // keyboard scrolling to its viewport.
              final scrollContext = _itemScrollController
                  .scrollController?.position.context.notificationContext;
              if (scrollContext != null) ScrollAction().invoke(intent, scrollContext);
              return null;
            },
          ),
        },
        child: Focus(child: list),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final r = Provider.of<ResponsiveProvider>(context);
    final isMini = r.smallerOrEqualTo(DeviceType.dock, false);
    final sectionFontSize =
        r.smallerOrEqualTo(DeviceType.zune, false) ? 24.0 : 32.0;
    final seekCapability = capabilityForRequest(
      context,
      (capabilities) => capabilities.seekRequest,
    );

    return LayoutBuilder(
      builder: (context, constraints) {
        // A minimized window on Windows is 0 x 0. The list divides by its
        // viewport size and is left with non-finite offsets, so drop it and
        // build a fresh one, placed on the current line, once the window is
        // back.
        if (constraints.maxWidth == 0 || constraints.maxHeight == 0) {
          _measuredScrollOffset = null;
          _lastConstraints = null;
          return const SizedBox.shrink();
        }

        final dpr = MediaQuery.devicePixelRatioOf(context);
        final scope = UnifiedCoverWallGlScope.maybeScopeOf(context);
        final externalHandle = widget.externalGlHandle ?? scope?.handle;
        final waitingForParentGl =
            externalHandle == null && (scope?.isInitializing ?? false);

        if (externalHandle != null) {
          // Defensive cleanup if a standalone controller was ever started
          // before the shared handle became available.
          _dropNativeController();
          if (_lastConstraints != constraints) {
            _lastConstraints = constraints;
            _snapPending = true;
          }
          final paddingSize =
              (isMini ? constraints.maxWidth : constraints.maxHeight) / 2;
          return SizedBox(
            key: _viewportKey,
            width: constraints.maxWidth,
            height: constraints.maxHeight,
            child: NativeLyricsSurface(
              controller: externalHandle.controller,
              textureId: externalHandle.textureId,
              usesExternalController: true,
              externalBackdropKey: externalHandle.backdropKey,
              lyrics: widget.lyrics,
              currentTimeMilliseconds: widget.currentTimeMilliseconds,
              activeLinesSet: _activeLinesSet,
              interpolatedTime: widget.interpolatedTime,
              sectionFontSize: sectionFontSize,
              seekCapability: seekCapability,
              itemScrollController: _itemScrollController,
              scrollOffsetController: _scrollOffsetController,
              itemPositionsListener: _itemPositionsListener,
              plain: _plain,
              paddingSize: paddingSize,
              initialScrollIndex: _targetLines.isEmpty ? 0 : _centreIndex(),
              initialAlignment: _targetLines.isEmpty ? 0 : 0.5,
              viewportWidth: constraints.maxWidth,
              viewportHeight: constraints.maxHeight,
            ),
          );
        }

        // Lyrics that showed over a scene stay until the covers can draw them.
        if (waitingForParentGl && !_wasOverScene) {
          return const SizedBox.shrink();
        }

        final nativeController = _nativeController;
        final nativeTextureId = _nativeTextureId;
        if (_nativeGlEnabled &&
            !waitingForParentGl &&
            !_nativeInitFailed &&
            nativeTextureId == null &&
            !_nativeInitializing) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (!mounted) return;
            _maybeInitNativeGl(
              constraints.maxWidth,
              constraints.maxHeight,
              dpr,
            );
          });
        }

        if (_nativeGlEnabled &&
            !_nativeInitFailed &&
            nativeTextureId != null &&
            nativeController != null) {
          if (_lastConstraints != constraints) {
            _lastConstraints = constraints;
            _snapPending = true;
          }
          final paddingSize =
              (isMini ? constraints.maxWidth : constraints.maxHeight) / 2;
          return SizedBox(
            key: _viewportKey,
            width: constraints.maxWidth,
            height: constraints.maxHeight,
            child: NativeLyricsSurface(
              controller: nativeController,
              textureId: nativeTextureId,
              lyrics: widget.lyrics,
              currentTimeMilliseconds: widget.currentTimeMilliseconds,
              activeLinesSet: _activeLinesSet,
              interpolatedTime: widget.interpolatedTime,
              sectionFontSize: sectionFontSize,
              seekCapability: seekCapability,
              itemScrollController: _itemScrollController,
              scrollOffsetController: _scrollOffsetController,
              itemPositionsListener: _itemPositionsListener,
              plain: _plain,
              paddingSize: paddingSize,
              initialScrollIndex: _targetLines.isEmpty ? 0 : _centreIndex(),
              initialAlignment: _targetLines.isEmpty ? 0 : 0.5,
              viewportWidth: constraints.maxWidth,
              viewportHeight: constraints.maxHeight,
            ),
          );
        }

        return ViewportGradientMaskScope(
          viewportKey: _viewportKey,
          scrollListenable: _itemPositionsListener.itemPositions,
          child: SizedBox(
            key: _viewportKey,
            width: constraints.maxWidth,
            height: constraints.maxHeight,
            child: _buildLyricsList(
              constraints,
              isMini,
              seekCapability,
              sectionFontSize,
            ),
          ),
        );
      },
    );
  }
}
