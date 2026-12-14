import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';

import '../../utils/logger.dart';
import '../router/router_animation.dart';

import './flip_text.dart';
import './flip_text_animation.dart';
import './utils/text_style_sheet.dart';

class _ParkedFlight {
  final Offset position;
  final FlipTextStyles styles;
  final TextScaler textScaler;
  final TextDirection textDirection;

  const _ParkedFlight({
    required this.position,
    required this.styles,
    required this.textScaler,
    required this.textDirection,
  });
}

class _ParkedFlightPainter extends CustomPainter {
  final ValueListenable<_ParkedFlight?> parkedFlight;
  final VoidCallback? onPainted;

  _ParkedFlightPainter(this.parkedFlight, {this.onPainted})
    : super(repaint: parkedFlight);

  @override
  void paint(Canvas canvas, Size size) {
    final flight = parkedFlight.value;
    if (flight == null) return;

    final textPainter = TextPainter(
      text: TextSpan(
        text: flight.styles.text,
        style: flight.styles.textStyle,
      ),
      textDirection: flight.textDirection,
      textScaler: flight.textScaler,
    )..layout();

    canvas.save();
    canvas.translate(flight.position.dx, flight.position.dy);
    canvas.scale(flight.styles.scale);
    textPainter.paint(canvas, Offset.zero);
    canvas.restore();
    textPainter.dispose();
    onPainted?.call();
  }

  @override
  bool shouldRepaint(covariant _ParkedFlightPainter oldDelegate) {
    return !identical(oldDelegate.parkedFlight, parkedFlight);
  }
}

class FlipAnimationManager extends StatefulWidget {
  final Widget child;

  const FlipAnimationManager({super.key, required this.child});

  static FlipAnimationManagerState? of(BuildContext context) {
    return context.findAncestorStateOfType<FlipAnimationManagerState>();
  }

  @override
  FlipAnimationManagerState createState() => FlipAnimationManagerState();
}

class FlipAnimationManagerState extends State<FlipAnimationManager> {
  // The texts that hold each key, the newest last, which is the one that
  // flies. A page opened over another with the same key holds it while it is
  // open, and the page under it holds it again once it closes.
  final Map<String, List<GlobalKey>> _holders = {};
  final Map<String, FlipTextPositions> _cachedPositions = {};
  final Map<String, FlipTextStyles> _cachedStyles = {};
  final Map<GlobalKey, FlipTextStyles> _holderStyles = {};
  final GlobalKey<OverlayState> _localOverlayKey = GlobalKey<OverlayState>();
  final Set<String> _hiddenKeys = <String>{};
  final Set<GlobalKey> _hiddenHolders = <GlobalKey>{};
  final List<OverlayEntry> _overlayEntries = [];
  final ValueNotifier<_ParkedFlight?> _parkedFlight =
      ValueNotifier<_ParkedFlight?>(null);

  int _activeFlightId = 0;
  int _parkedFlightPaintCount = 0;
  Completer<bool>? _activeCompleter;
  bool _disposing = false;
  (Size, double, EdgeInsets, EdgeInsets, EdgeInsets)? _viewportMetrics;

  bool isKeyHidden(String key) => _hiddenKeys.contains(key);

  @visibleForTesting
  bool get hasParkedFlight => _parkedFlight.value != null;

  @visibleForTesting
  int get parkedFlightPaintCount => _parkedFlightPaintCount;

  bool get _hasActiveFlight =>
      _activeCompleter != null && !_activeCompleter!.isCompleted;

  bool get _inBuildPhase =>
      SchedulerBinding.instance.schedulerPhase ==
      SchedulerPhase.persistentCallbacks;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final media = MediaQuery.of(context);
    final metrics = (
      media.size,
      media.devicePixelRatio,
      media.padding,
      media.viewPadding,
      media.viewInsets,
    );
    if (_viewportMetrics != null && metrics != _viewportMetrics) {
      _cachedPositions.clear();
      final flightId = _activeFlightId;
      if (_hasActiveFlight) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || flightId != _activeFlightId) return;
          _cancelActiveFlight();
        });
      }
    }
    _viewportMetrics = metrics;
  }

  @override
  void dispose() {
    _disposing = true;
    _activeFlightId++;
    _cancelActiveFlight();
    _parkedFlight.dispose();
    super.dispose();
  }

  void registerStyle(
    String key,
    FlipTextStyles styles, [
    GlobalKey? globalKey,
  ]) {
    if (globalKey != null) {
      _holderStyles[globalKey] = styles;
    }
    final activeHolder = _holder(key);
    if (globalKey == null ||
        activeHolder == null ||
        activeHolder == globalKey) {
      _cachedStyles[key] = styles;
    }
  }

  GlobalKey? _holder(String key) => _holders[key]?.lastOrNull;

  FlipTextStyles? _styleForKey(String key) {
    final holder = _holder(key);
    if (holder != null) {
      final holderStyle = _holderStyles[holder];
      if (holderStyle != null) return holderStyle;
    }
    return _cachedStyles[key];
  }

  void registerKey(String key, GlobalKey globalKey) {
    final holders = _holders.putIfAbsent(key, () => []);
    holders.remove(globalKey);
    holders.add(globalKey);
    final holderStyle = _holderStyles[globalKey];
    if (holderStyle != null) {
      _cachedStyles[key] = holderStyle;
    }

    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      cachePositionWithKey(key);
    });
  }

  /// Forgets the text [globalKey] under [key]. When it was the one that flies,
  /// where it was is forgotten too, so that no flight starts or ends there.
  void unregisterKey(String key, GlobalKey globalKey) {
    _hiddenHolders.remove(globalKey);
    _holderStyles.remove(globalKey);
    final holders = _holders[key];
    if (holders == null) return;
    final held = holders.lastOrNull == globalKey;
    holders.remove(globalKey);
    if (holders.isEmpty) _holders.remove(key);
    if (held) {
      _cachedPositions.remove(key);
      final nextHolder = _holder(key);
      if (nextHolder != null) {
        final nextStyle = _holderStyles[nextHolder];
        if (nextStyle != null) {
          _cachedStyles[key] = nextStyle;
        }
      } else {
        _cachedStyles.remove(key);
      }
    }
  }

  void cachePositionWithKey(String key) {
    final globalKey = _holder(key);
    if (globalKey != null) {
      final position = getPosition(key, globalKey);
      if (position != null) {
        _cachedPositions[key] = position;
      }
    }
  }

  /// Clears cached text positions without cancelling any active flight.
  void invalidateCachedPositions() {
    _cachedPositions.clear();
  }

  OverlayState? _resolveOverlay() {
    return _localOverlayKey.currentState ?? Overlay.maybeOf(context);
  }

  void _removeOverlayEntries() {
    for (final overlayEntry in _overlayEntries) {
      overlayEntry.remove();
    }
    _overlayEntries.clear();
  }

  void _setVisibility(GlobalKey holder, bool visible) {
    final context = holder.currentContext;
    if (context != null && context.mounted) {
      final state = context.findAncestorStateOfType<FlipTextState>();
      state?.setVisibility(visible);
    }
  }

  void _syncHolderVisibility(Iterable<GlobalKey> holders, bool visible) {
    final list = List<GlobalKey>.of(holders);
    if (list.isEmpty) return;
    // Defer visibility restoration during build so cancelling an active flight
    // never triggers setState() on an already-built sibling subtree. Hiding
    // (visible == false) must take effect on Frame 1 so the stationary source
    // does not double-render underneath _ParkedFlightPainter.
    if (_inBuildPhase && visible) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || _disposing) return;
        for (final holder in list) {
          if (_hiddenHolders.contains(holder)) continue;
          _setVisibility(holder, true);
        }
      });
      return;
    }
    for (final holder in list) {
      _setVisibility(holder, visible);
    }
  }

  void _setVisibilityForKey(String key, bool visible) {
    final holders = _holders[key];
    if (holders == null) return;
    final list = List<GlobalKey>.of(holders);
    if (!visible) {
      _hiddenHolders.addAll(list);
    }
    _syncHolderVisibility(list, visible);
  }

  void _cancelActiveFlight({Set<String> keepHiddenKeys = const <String>{}}) {
    _parkedFlight.value = null;
    _removeOverlayEntries();

    final keysToUnhide = _hiddenKeys
        .where((key) => !keepHiddenKeys.contains(key))
        .toList();
    for (final key in keysToUnhide) {
      _hiddenKeys.remove(key);
    }

    if (!_disposing) {
      final keptHolders = <GlobalKey>{
        for (final key in keepHiddenKeys) ...?_holders[key],
      };
      final holdersToRestore = <GlobalKey>{
        for (final holder in _hiddenHolders)
          if (!keptHolders.contains(holder)) holder,
        for (final key in keysToUnhide) ...?_holders[key],
      };
      _hiddenHolders.removeAll(holdersToRestore);
      _syncHolderVisibility(holdersToRestore, true);
    } else {
      _hiddenHolders.clear();
      _hiddenKeys.clear();
    }

    final completer = _activeCompleter;
    _activeCompleter = null;
    if (completer != null && !completer.isCompleted) {
      completer.complete(false);
    }
  }

  void _completeActiveFlight(int flightId, String fromKey, String toKey) {
    if (flightId != _activeFlightId || !mounted) return;
    _parkedFlight.value = null;
    _removeOverlayEntries();

    _hiddenKeys.remove(fromKey);
    _hiddenKeys.remove(toKey);

    if (!_disposing) {
      final holdersToRestore = <GlobalKey>{
        ..._hiddenHolders,
        ...?_holders[fromKey],
        ...?_holders[toKey],
      };
      _hiddenHolders.clear();
      for (final holder in holdersToRestore) {
        _setVisibility(holder, true);
      }
    } else {
      _hiddenHolders.clear();
    }

    final completer = _activeCompleter;
    _activeCompleter = null;
    if (completer != null && !completer.isCompleted) {
      completer.complete(true);
    }
  }

  Future<bool> flipAnimation(String fromKey, String toKey) async {
    final int flightId = ++_activeFlightId;
    if (MediaQuery.maybeDisableAnimationsOf(context) ?? false) {
      _cancelActiveFlight();
      return false;
    }
    _cancelActiveFlight(keepHiddenKeys: {fromKey, toKey});

    // Where the texts are as the page changes: a text that leaves with the
    // old page is gone, and its place forgotten, after the frame.
    cachePositionWithKey(fromKey);
    cachePositionWithKey(toKey);
    final fromBefore = _cachedPositions[fromKey];
    final toBefore = _cachedPositions[toKey];
    final fromStylesBefore = _styleForKey(fromKey);
    final toStylesBefore = _styleForKey(toKey);

    // Synchronously reserve visibility so newly mounted destinations are
    // invisible on their very first frame, and paint the source title via
    // _ParkedFlightPainter so Frame 1 never has a blank gap.
    _hiddenKeys.add(fromKey);
    _hiddenKeys.add(toKey);
    _setVisibilityForKey(fromKey, false);
    _setVisibilityForKey(toKey, false);
    if (fromBefore != null && fromStylesBefore != null) {
      _parkedFlight.value = _ParkedFlight(
        position: fromBefore.position,
        styles: fromStylesBefore,
        textScaler: MediaQuery.maybeTextScalerOf(context) ?? TextScaler.noScaling,
        textDirection: Directionality.maybeOf(context) ?? TextDirection.ltr,
      );
    }

    final completer = Completer<bool>();
    _activeCompleter = completer;

    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (flightId != _activeFlightId || !mounted) return;
      _parkedFlight.value = null;

      if (fromBefore == null) {
        cachePositionWithKey(fromKey);
      }
      cachePositionWithKey(toKey);

      final fromPosition = fromBefore ?? _cachedPositions[fromKey];
      final toPosition = _cachedPositions[toKey] ?? toBefore;
      final fromStyles = fromStylesBefore ?? _styleForKey(fromKey);
      final toStyles = _styleForKey(toKey) ?? toStylesBefore;

      // Ensure any holders mounted during this frame are tracked and hidden,
      // and restore any holders that no longer belong to fromKey or toKey.
      final activeHolders = <GlobalKey>{
        ...?_holders[fromKey],
        ...?_holders[toKey],
      };
      final staleHolders = _hiddenHolders
          .where((holder) => !activeHolders.contains(holder))
          .toList();
      for (final holder in staleHolders) {
        _hiddenHolders.remove(holder);
        _setVisibility(holder, true);
      }
      _setVisibilityForKey(fromKey, false);
      _setVisibilityForKey(toKey, false);

      final overlay = _resolveOverlay();
      if (overlay == null ||
          fromPosition == null ||
          toPosition == null ||
          fromStyles == null ||
          toStyles == null ||
          (!fromPosition.context.mounted && !toPosition.context.mounted)) {
        _cancelActiveFlight();
        return;
      }

      final flyingText = toPosition.context.mounted
          ? toStyles.text
          : fromStyles.text;

      late final OverlayEntry overlayEntry;
      overlayEntry = OverlayEntry(
        builder: (context) => FlipTextAnimation(
          fromPositions: fromPosition,
          toPositions: toPosition,
          fromStyles: fromStyles,
          toStyles: toStyles,
          text: flyingText,
          onAnimationComplete: () {
            if (flightId != _activeFlightId || !mounted) return;
            _completeActiveFlight(flightId, fromKey, toKey);
          },
        ),
      );

      _overlayEntries.add(overlayEntry);
      overlay.insert(overlayEntry);
    });

    return completer.future;
  }

  double? getFontVariationValue(List<FontVariation>? variations, String name) {
    if (variations == null) return null;

    for (final variation in variations) {
      if (variation.axis == name) {
        return variation.value;
      }
    }
    return null;
  }

  FlipTextPositions? getPosition(String key, GlobalKey globalKey) {
    final context = globalKey.currentContext;

    if (context == null) {
      logger.w("Context not found: $key");
      return null;
    }

    if (!context.mounted) {
      logger.w("Widget not mounted: $key");
      return null;
    }

    final renderObject = context.findRenderObject();
    if (renderObject is! RenderBox ||
        !renderObject.attached ||
        !renderObject.hasSize) {
      return null;
    }

    final overlay = _resolveOverlay();
    if (overlay == null) {
      return null;
    }

    final overlayRenderObject = overlay.context.findRenderObject();
    if (overlayRenderObject is! RenderBox ||
        !overlayRenderObject.attached ||
        !overlayRenderObject.hasSize) {
      return null;
    }

    // A text on a page is where it rests, not where the page's transition
    // paints it for now: the copy flies there and the text shows there.
    final position =
        restingPositionInPage(context, overlayRenderObject) ??
        renderObject.localToGlobal(Offset.zero, ancestor: overlayRenderObject);

    return FlipTextPositions(context: context, position: position);
  }

  @override
  Widget build(BuildContext context) {
    return Stack(
      fit: StackFit.passthrough,
      children: [
        widget.child,
        Positioned.fill(
          child: IgnorePointer(
            child: ExcludeSemantics(
              child: CustomPaint(
                painter: _ParkedFlightPainter(
                  _parkedFlight,
                  onPainted: () => _parkedFlightPaintCount++,
                ),
              ),
            ),
          ),
        ),
        Positioned.fill(
          child: IgnorePointer(
            child: ExcludeSemantics(
              child: Overlay(key: _localOverlayKey),
            ),
          ),
        ),
      ],
    );
  }
}
