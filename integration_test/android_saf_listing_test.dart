import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/screens/library_home/library_home.dart';
import 'package:rune/utils/api/fetch_media_files.dart';
import 'package:rune/utils/api/set_sync_settings.dart';

import 'android_saf_test_support.dart';

const _authority = 'ci.not.rune.testing.saflisting.documents';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('an incomplete SAF listing preserves the catalog', (
    tester,
  ) async {
    expect(Platform.isAndroid, isTrue);
    final fixture = Directory('/sdcard/Documents/rune-saf-listing-fixture');
    final root = Directory('${fixture.path}/library');
    final album = Directory('${root.path}/Album');
    final track = File('${album.path}/startup_0.ogg');
    final fault = File('${fixture.path}/return-null');
    final library = await openGrantedFixture(
      tester,
      'test',
      authority: _authority,
      prepareFixture: () async {
        expect(await root.list().toList(), isEmpty);
        await album.create();
        final audio = await rootBundle.load('assets/startup_0.ogg');
        await track.writeAsBytes(
          audio.buffer.asUint8List(audio.offsetInBytes, audio.lengthInBytes),
        );
      },
    );
    final manager = tester
        .element(find.byType(LibraryHomePage))
        .read<LibraryManagerProvider>();
    final recordId = library.openRecord!.recordId;
    await setSyncSettings(
      const SyncSettingsChange(
        missingHostFile: MissingHostFilePolicy.removeEverywhere,
      ),
    );

    Future<TaskStatus> scan() async {
      await manager.scanLibrary(recordId);
      return manager.waitForScanToComplete(recordId);
    }

    Future<(String, String, int)> trackIdentity({String? expectedPath}) async {
      final tracks = await fetchMediaFiles(0, 2);
      expect(tracks, hasLength(1));
      final file = tracks.single;
      if (expectedPath != null) expect(file.path, expectedPath);
      expect(file.track, isNotEmpty);
      return (file.libraryId, file.track, file.id);
    }

    const trackPath = 'Album/startup_0.ogg';
    final original = await trackIdentity(expectedPath: trackPath);
    await fault.create();
    try {
      final outcome = await scan();
      expect(await track.exists(), isTrue);
      expect(await trackIdentity(expectedPath: trackPath), original);
      expect(outcome, TaskStatus.failed);
    } finally {
      await fault.delete();
    }

    expect(await scan(), TaskStatus.finished);
    expect(await trackIdentity(expectedPath: trackPath), original);

    await album.rename('${fixture.path}/parked');
    // A complete but empty media folder is subject to the empty-folder guard.
    expect(await scan(), TaskStatus.failed);
    expect(await trackIdentity(), original);

    // Once the listing shows the folder is still mounted, honor Remove Everywhere.
    await Directory('${root.path}/still-mounted').create();
    expect(await scan(), TaskStatus.finished);
    expect(await fetchMediaFiles(0, 2), isEmpty);
    debugPrint('Verified Android SAF listing: retained row ${original.$3}');
  }, timeout: const Timeout(Duration(minutes: 4)));
}
