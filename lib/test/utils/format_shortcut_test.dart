import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/format_shortcut.dart';
import 'package:rune/utils/navigation/build_shortcuts.dart';
import 'package:rune/utils/navigation/controller_intent.dart';
import 'package:rune/utils/platform.dart';
import 'package:rune/widgets/playback_controller/constants/controller_items.dart';

ControllerEntry _entry(String id) =>
    controllerItems.firstWhere((entry) => entry.id == id);

void main() {
  const expectedDesktopWinLinux = <String, String>{
    'previous': 'Ctrl+←',
    'toggle': 'Ctrl+P',
    'next': 'Ctrl+→',
    'playlist': 'Ctrl+Q',
    'cover_wall': 'Alt+N',
    'lyric': 'Ctrl+L',
    'fullscreen': 'F11',
  };

  const expectedMacOS = <String, String>{
    'previous': 'Ctrl+←',
    'toggle': 'Ctrl+P',
    'next': 'Ctrl+→',
    'playlist': 'Ctrl+Q',
    'cover_wall': '⌥+N',
    'lyric': 'Ctrl+L',
    'fullscreen': 'F11',
  };

  const expectedIPadOS = <String, String?>{
    'previous': '⌃+←',
    'toggle': '⌃+P',
    'next': '⌃+→',
    'playlist': '⌃+Q',
    'cover_wall': '⌥+N',
    'lyric': '⌃+L',
    'fullscreen': null,
  };

  group('formatShortcut and ControllerEntry.shortcutHint', () {
    for (final platform in [TargetPlatform.windows, TargetPlatform.linux]) {
      test('formats controller hints on $platform', () {
        for (final MapEntry(:key, :value) in expectedDesktopWinLinux.entries) {
          expect(
            _entry(key).shortcutHint(platform: platform),
            value,
            reason: '$key on $platform',
          );
        }
      });
    }

    test('preserves desktop conventions on macOS', () {
      for (final MapEntry(:key, :value) in expectedMacOS.entries) {
        expect(
          _entry(key).shortcutHint(platform: TargetPlatform.macOS),
          value,
          reason: '$key on macOS',
        );
      }
    });

    for (final device in [IosDevice.iPad, IosDevice.mac]) {
      test('uses Apple modifier symbols and hides F11 on iOS ($device)', () {
        for (final MapEntry(:key, :value) in expectedIPadOS.entries) {
          expect(
            _entry(key).shortcutHint(
              platform: TargetPlatform.iOS,
              device: device,
            ),
            value,
            reason: '$key on iOS $device',
          );
        }
      });
    }

    for (final device in <IosDevice?>[IosDevice.iPhone, null]) {
      test('hides all shortcut hints on iOS ($device)', () {
        for (final entry in controllerItems) {
          expect(
            entry.shortcutHint(platform: TargetPlatform.iOS, device: device),
            isNull,
            reason: '${entry.id} on iOS $device',
          );
        }
      });
    }

    test('hides all shortcut hints on Android', () {
      for (final entry in controllerItems) {
        expect(
          entry.shortcutHint(platform: TargetPlatform.android),
          isNull,
          reason: '${entry.id} on Android',
        );
      }
    });

    test('formats shift, meta, arrows and bare keys across platforms', () {
      const chord = SingleActivator(
        LogicalKeyboardKey.keyK,
        control: true,
        alt: true,
        shift: true,
        meta: true,
      );
      expect(
        formatShortcut(
          chord,
          platform: TargetPlatform.iOS,
          device: IosDevice.iPad,
        ),
        '⌃+⌥+⇧+⌘+K',
      );
      expect(
        formatShortcut(chord, platform: TargetPlatform.macOS),
        'Ctrl+⌥+Shift+⌘+K',
      );
      expect(
        formatShortcut(chord, platform: TargetPlatform.windows),
        'Ctrl+Alt+Shift+Win+K',
      );
      expect(
        formatShortcut(chord, platform: TargetPlatform.linux),
        'Ctrl+Alt+Shift+Super+K',
      );

      expect(
        formatShortcutHint(
          const [SingleActivator(LogicalKeyboardKey.space)],
          platform: TargetPlatform.windows,
        ),
        'Space',
      );
      expect(
        formatShortcut(
          const SingleActivator(LogicalKeyboardKey.f11),
          platform: TargetPlatform.iOS,
          device: IosDevice.iPad,
        ),
        isNull,
      );
    });
  });

  group('buildShortcuts and single-source consistency', () {
    test('keeps F11 registered in buildShortcuts while omitting its iOS hint', () {
      const f11 = SingleActivator(LogicalKeyboardKey.f11);

      final table = buildShortcuts();
      final intent = table[f11];
      expect(intent, isA<ControllerIntent>());
      expect((intent as ControllerIntent).entry.id, 'fullscreen');

      expect(
        _entry('fullscreen').shortcutHint(
          platform: TargetPlatform.iOS,
          device: IosDevice.iPad,
        ),
        isNull,
      );
      expect(
        _entry('fullscreen').shortcutHint(platform: TargetPlatform.windows),
        'F11',
      );
    });

    test('every non-null menu hint comes from a registered shortcut', () {
      final scenarios = <(TargetPlatform, IosDevice?)>[
        (TargetPlatform.windows, null),
        (TargetPlatform.linux, null),
        (TargetPlatform.macOS, null),
        (TargetPlatform.iOS, IosDevice.iPad),
        (TargetPlatform.iOS, IosDevice.mac),
        (TargetPlatform.iOS, IosDevice.iPhone),
        (TargetPlatform.android, null),
      ];

      final table = buildShortcuts();
      for (final (platform, device) in scenarios) {
        for (final entry in controllerItems) {
          final hint = entry.shortcutHint(platform: platform, device: device);

          final registeredForEntry = [
            for (final MapEntry(:key, :value) in table.entries)
              if (value is ControllerIntent && value.entry.id == entry.id) key,
          ];
          if (hint != null) {
            expect(
              registeredForEntry.any(
                (activator) =>
                    formatShortcut(
                      activator,
                      platform: platform,
                      device: device,
                    ) ==
                    hint,
              ),
              isTrue,
              reason:
                  '${entry.id} hint "$hint" on $platform ($device) must match a registered shortcut',
            );
          }
        }
      }
    });
  });
}
