import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/tray_manager.dart';
import 'package:rune/widgets/visualizer/visualizer_loading_indicator.dart';

void main() {
  group('isKdeDesktop', () {
    test('detects KDE across case and colon-separated desktop lists', () {
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'KDE'}), isTrue);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'kde'}), isTrue);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'KDE:Plasma'}), isTrue);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'ubuntu:KDE'}), isTrue);
    });

    test('returns false for non-KDE desktops and missing env var', () {
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'GNOME'}), isFalse);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'sway'}), isFalse);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': 'Hyprland'}), isFalse);
      expect(isKdeDesktop(const {'XDG_CURRENT_DESKTOP': ''}), isFalse);
      expect(isKdeDesktop(const {}), isFalse);
    });
  });

  group('TrayManager.resolveTrayIcon', () {
    test('selects KDE-padded SVGs on non-Flatpak KDE for light and dark', () {
      final lightIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: false,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.dark,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
      );
      expect(lightIcon.path, 'assets/linux-tray-kde-light.svg');
      expect(lightIcon.isInstalled, isFalse);

      final darkIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: false,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
      );
      expect(darkIcon.path, 'assets/linux-tray-kde-dark.svg');
      expect(darkIcon.isInstalled, isFalse);
    });

    test('selects KDE-padded installed icon names on Flatpak KDE when installed',
        () {
      final queried = <String>[];
      bool iconExists(String iconName) {
        queried.add(iconName);
        return true;
      }

      final lightIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'light',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
        flatpakIconExists: iconExists,
      );
      expect(lightIcon.path, 'ci.not.Rune-tray-kde-light');
      expect(lightIcon.isInstalled, isTrue);

      final darkIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'dark',
        platformBrightness: Brightness.dark,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
        flatpakIconExists: iconExists,
      );
      expect(darkIcon.path, 'ci.not.Rune-tray-kde-dark');
      expect(darkIcon.isInstalled, isTrue);
      expect(
        queried,
        ['ci.not.Rune-tray-kde-light', 'ci.not.Rune-tray-kde-dark'],
      );
    });

    test('falls back to standard installed icon on Flatpak KDE when KDE icon is missing',
        () {
      final lightIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'light',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
        flatpakIconExists: (_) => false,
      );
      expect(lightIcon.path, 'ci.not.Rune-tray-light');
      expect(lightIcon.isInstalled, isTrue);

      final darkIcon = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'dark',
        platformBrightness: Brightness.dark,
        environment: const {'XDG_CURRENT_DESKTOP': 'KDE'},
        flatpakIconExists: (_) => false,
      );
      expect(darkIcon.path, 'ci.not.Rune-tray-dark');
      expect(darkIcon.isInstalled, isTrue);
    });

    test('keeps original icons on GNOME and Sway/Waybar', () {
      final gnomeAuto = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: false,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'GNOME'},
      );
      expect(gnomeAuto.path, 'assets/linux-tray-light.svg');
      expect(gnomeAuto.isInstalled, isFalse);

      final gnomeFlatpak = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'GNOME'},
      );
      expect(gnomeFlatpak.path, 'ci.not.Rune-tray-light');
      expect(gnomeFlatpak.isInstalled, isTrue);

      final swayDark = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: false,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.light,
        environment: const {'XDG_CURRENT_DESKTOP': 'sway'},
      );
      expect(swayDark.path, 'assets/linux-tray-dark.svg');
      expect(swayDark.isInstalled, isFalse);

      final hyprlandFlatpak = TrayManager.resolveTrayIcon(
        isMacOS: false,
        isWindows: false,
        isLinux: true,
        isFlatpak: true,
        trayIconColorMode: 'auto',
        platformBrightness: Brightness.dark,
        environment: const {'XDG_CURRENT_DESKTOP': 'Hyprland'},
      );
      expect(hyprlandFlatpak.path, 'ci.not.Rune-tray-light');
      expect(hyprlandFlatpak.isInstalled, isTrue);
    });

    test('visualizer loading indicator still uses original linux-tray-light.svg', () {
      expect(
        VisualizerLoadingIndicator.gearAsset,
        'assets/linux-tray-light.svg',
      );
    });
  });
}
