import 'dart:io';

import 'package:macos_secure_bookmarks/macos_secure_bookmarks.dart';

import '../atomic_json_storage.dart';
import '../platform.dart';
import '../settings_manager.dart';

import '../../utils/rune_log.dart';

class MacSecureManager {
  static const storageKey = 'rune-secure-bookmarks';

  static final MacSecureManager _instance = MacSecureManager._internal();
  factory MacSecureManager() => _instance;

  late AtomicJsonStorage _storage;
  bool _initialized = false;
  Future<void>? completed;

  MacSecureManager._internal() {
    completed = _init();
  }

  Future<void> _init() async {
    if (!isApplePlatform()) return;
    if (_initialized) return;

    final path = await getSettingsPath();
    info$("Initializing secure bookmarks at: $path");

    _storage = AtomicJsonStorage(storageKey, path);

    await _storage.init();

    await loadBookmark();

    _initialized = true;
  }

  /// Whether the platform has security-scoped bookmarks: macOS and iOS, but
  /// not tvOS, which has no folders for the user to grant.
  static isApplePlatform() {
    return Platform.isMacOS || (Platform.isIOS && !isTvOS);
  }

  Future<void> saveBookmark(String dir) async {
    if (!isApplePlatform()) return;
    await completed;
    final secureBookmarks = SecureBookmarks();

    final bookmark = await secureBookmarks.bookmark(Directory(dir));
    await _storage.write(dir, bookmark);
  }

  Future<void> loadBookmark() async {
    if (!isApplePlatform()) return;

    final secureBookmarks = SecureBookmarks();

    final dirs = _storage.getKeys().toList();

    for (final dir in dirs) {
      // A folder that was deleted, or sits on a drive that is not plugged in,
      // cannot be resolved. Skip it so that it does not stop Rune from
      // starting, and keep the bookmark in case the folder comes back.
      try {
        final bookmark = _storage.read(dir);
        if (bookmark is! String || bookmark.isEmpty) {
          warn$("Skipping invalid secure bookmark for $dir: missing bookmark data");
          continue;
        }
        final resolvedFile = await secureBookmarks.resolveBookmark(
          bookmark,
          isDirectory: true,
        );
        final started = await secureBookmarks
            .startAccessingSecurityScopedResource(resolvedFile);
        if (!started) {
          warn$(
            "Could not start accessing security-scoped resource for $dir "
            "(resolved: ${resolvedFile.path})",
          );
        }
      } catch (e, stack) {
        warn$("Skipping secure bookmark for $dir: $e\n$stack");
      }
    }
  }
}
