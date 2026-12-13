import 'package:flutter_test/flutter_test.dart';
import 'package:rune/utils/dialogs/file_dialog/pick_files.dart';
import 'package:rune/utils/platform.dart';

void main() {
  group('detectFlatpak', () {
    test('returns true on Linux when FLATPAK_ID is non-empty', () {
      var probedFile = false;
      expect(
        detectFlatpak(
          isLinux: true,
          environment: const {'FLATPAK_ID': 'ci.not.Rune'},
          flatpakInfoExists: () {
            probedFile = true;
            return false;
          },
        ),
        isTrue,
      );
      expect(probedFile, isFalse);
    });

    test('falls back to /.flatpak-info when FLATPAK_ID is missing or empty', () {
      expect(
        detectFlatpak(
          isLinux: true,
          environment: const {},
          flatpakInfoExists: () => true,
        ),
        isTrue,
      );
      expect(
        detectFlatpak(
          isLinux: true,
          environment: const {'FLATPAK_ID': ''},
          flatpakInfoExists: () => true,
        ),
        isTrue,
      );
    });

    test('returns false on native Linux without FLATPAK_ID or /.flatpak-info', () {
      expect(
        detectFlatpak(
          isLinux: true,
          environment: const {},
          flatpakInfoExists: () => false,
        ),
        isFalse,
      );
    });

    test('returns false off Linux even if FLATPAK_ID or file check is true', () {
      expect(
        detectFlatpak(
          isLinux: false,
          environment: const {'FLATPAK_ID': 'ci.not.Rune'},
          flatpakInfoExists: () => true,
        ),
        isFalse,
      );
    });
  });

  group('resolveRuneFileDialogAvailable', () {
    test('disables custom file dialog on Linux Flatpak so portal is used', () {
      expect(
        resolveRuneFileDialogAvailable(
          isWindows: false,
          isLinux: true,
          isFlatpak: true,
        ),
        isFalse,
      );
    });

    test('enables custom file dialog on native Linux and Windows', () {
      expect(
        resolveRuneFileDialogAvailable(
          isWindows: false,
          isLinux: true,
          isFlatpak: false,
        ),
        isTrue,
      );
      expect(
        resolveRuneFileDialogAvailable(
          isWindows: true,
          isLinux: false,
          isFlatpak: false,
        ),
        isTrue,
      );
    });

    test('disables custom file dialog on macOS, iOS, and Android', () {
      expect(
        resolveRuneFileDialogAvailable(
          isWindows: false,
          isLinux: false,
          isFlatpak: false,
        ),
        isFalse,
      );
    });
  });
}
