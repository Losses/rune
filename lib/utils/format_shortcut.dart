import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'platform.dart';

/// Whether a menu hint for [activator] should be shown on [platform].
///
/// Keyboard bindings stay registered in `buildShortcuts()` on every platform
/// (for example F11 fullscreen on Android/ChromeOS or keyboards with F-keys),
/// while hints for keys absent from Apple's iPadOS keyboards (such as F11) are
/// omitted from menus.
bool isShortcutHintShown(SingleActivator activator, TargetPlatform platform) {
  if (activator.trigger == LogicalKeyboardKey.f11 &&
      platform == TargetPlatform.iOS) {
    return false;
  }
  return true;
}

bool _hasModifier(SingleActivator activator) =>
    activator.control || activator.alt || activator.shift || activator.meta;

/// Formats [activator] as a menu shortcut hint for [platform] and [device].
///
/// When [platform] is omitted, [defaultTargetPlatform] and the detected
/// [iosDevice] are used. When [platform] is explicitly supplied, [device] is
/// not inferred from ambient [iosDevice] so cross-platform callers and tests
/// stay isolated.
///
/// Returns `null` on Android and iPhone (or an undetected iOS device), where
/// compact menus omit shortcut hints while keeping shortcuts registered, or
/// when [activator] should not display a hint on [platform].
String? formatShortcut(
  SingleActivator activator, {
  TargetPlatform? platform,
  IosDevice? device,
}) {
  final target = platform ?? defaultTargetPlatform;
  final currentIosDevice = device ?? (platform == null ? iosDevice : null);

  if (target == TargetPlatform.android) return null;
  if (target == TargetPlatform.iOS &&
      currentIosDevice != IosDevice.iPad &&
      currentIosDevice != IosDevice.mac) {
    return null;
  }
  if (!isShortcutHintShown(activator, target)) return null;

  final keyLabel = _formatTriggerKey(activator.trigger);
  if (keyLabel.isEmpty) return null;

  final parts = <String>[];
  switch (target) {
    case TargetPlatform.iOS:
      if (activator.control) parts.add('⌃');
      if (activator.alt) parts.add('⌥');
      if (activator.shift) parts.add('⇧');
      if (activator.meta) parts.add('⌘');
    case TargetPlatform.macOS:
      if (activator.control) parts.add('Ctrl');
      if (activator.alt) parts.add('⌥');
      if (activator.shift) parts.add('Shift');
      if (activator.meta) parts.add('⌘');
    case TargetPlatform.windows:
    case TargetPlatform.linux:
    case TargetPlatform.fuchsia:
      if (activator.control) parts.add('Ctrl');
      if (activator.alt) parts.add('Alt');
      if (activator.shift) parts.add('Shift');
      if (activator.meta) {
        parts.add(target == TargetPlatform.windows ? 'Win' : 'Super');
      }
    case TargetPlatform.android:
      return null;
  }

  parts.add(keyLabel);
  return parts.join('+');
}

/// Picks the display binding from [shortcuts] and formats it for [platform]
/// and [device], preferring a modifier-chord shortcut over a bare key.
///
/// Returns `null` when [shortcuts] has no hintable binding for [platform] or
/// when shortcut hints are hidden on the device.
String? formatShortcutHint(
  List<SingleActivator>? shortcuts, {
  TargetPlatform? platform,
  IosDevice? device,
}) {
  if (shortcuts == null || shortcuts.isEmpty) return null;

  final target = platform ?? defaultTargetPlatform;
  final candidates = [
    for (final shortcut in shortcuts)
      if (isShortcutHintShown(shortcut, target)) shortcut,
  ];
  if (candidates.isEmpty) return null;

  final chosen = candidates.firstWhere(
    _hasModifier,
    orElse: () => candidates.first,
  );
  return formatShortcut(chosen, platform: platform, device: device);
}

String _formatTriggerKey(LogicalKeyboardKey key) {
  if (key == LogicalKeyboardKey.arrowLeft) return '←';
  if (key == LogicalKeyboardKey.arrowRight) return '→';
  if (key == LogicalKeyboardKey.arrowUp) return '↑';
  if (key == LogicalKeyboardKey.arrowDown) return '↓';
  if (key == LogicalKeyboardKey.space) return 'Space';
  if (key == LogicalKeyboardKey.escape) return 'Esc';
  if (key == LogicalKeyboardKey.enter) return 'Enter';
  if (key == LogicalKeyboardKey.backspace) return 'Backspace';
  if (key == LogicalKeyboardKey.tab) return 'Tab';

  final label = key.keyLabel;
  if (label.length == 1) {
    return label.toUpperCase();
  }
  return label;
}
