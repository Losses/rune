import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/utils/dialogs/file_dialog/file_dialog.dart';
import 'package:rune/utils/dialogs/file_dialog/file_dialog_controller.dart';
import 'package:rune/utils/dialogs/file_dialog/file_dialog_model.dart';
import 'package:rune/utils/dialogs/file_dialog/file_dialog_thumbnails.dart';
import 'package:rune/utils/dialogs/file_dialog/file_dialog_window.dart';
import 'package:rune/utils/dialogs/file_dialog/widgets/items_view.dart';
import 'package:rune/utils/settings_manager.dart';
import 'package:rune/utils/storage_key_manager.dart';

class _TestResponsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  bool smallerOrEqualTo(DeviceType type, [bool autoOrientation = true]) =>
      false;

  @override
  DeviceType getActiveDeviceType(List<DeviceType> deviceTypes) =>
      DeviceType.desktop;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel('plugins.it_nomads.com/flutter_secure_storage');
  final storage = <String, String>{};

  setUpAll(() async {
    SettingsManager.useInMemoryForTesting();
    StorageKeyManager.initialize(null);
    await SettingsManager().getValue<String>('file-dialog-opendal-test');
  });

  setUp(() async {
    storage.clear();
    await SettingsManager().removeValue('file_dialog_last_folder');
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          final args = call.arguments as Map<dynamic, dynamic>?;
          final key = args?['key'] as String?;
          switch (call.method) {
            case 'read':
              return storage[key];
            case 'write':
              if (key != null && args?['value'] is String) {
                storage[key] = args!['value'] as String;
              }
              return null;
            case 'delete':
              storage.remove(key);
              return null;
            default:
              return null;
          }
        });
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
  });

  const webDavService = OpenDalLibraryServiceWebDav(
    endpoint: 'https://dav.example.com:8443/webdav',
    root: '/',
    username: 'alice',
    password: 'super-secret-password',
  );

  const s3Service = OpenDalLibraryServiceS3(
    endpoint: 'https://s3.example.com',
    bucket: 'my-music-bucket',
    region: 'us-east-1',
    root: '/',
    accessKeyId: 'AKIAEXAMPLE',
    secretAccessKey: 's3-super-secret-key',
  );

  test('openDalRootLabel extracts WebDAV host and S3 bucket name', () {
    expect(openDalRootLabel(webDavService), 'dav.example.com');
    expect(openDalRootLabel(s3Service), 'my-music-bucket');
  });

  test('parentOf navigates OpenDAL subfolders up to empty root', () {
    const root = FileDialogRootOpenDal(service: s3Service);
    const deep = FileDialogLocation(root: root, path: 'albums/jazz');
    const top = FileDialogLocation(root: root, path: 'albums');
    const empty = FileDialogLocation(root: root, path: '');

    expect(parentOf(deep), top);
    expect(parentOf(top), empty);
    expect(parentOf(empty), isNull);
  });

  test(
    'FileDialogController uses synthetic remote place and never persists OpenDAL credentials',
    () async {
      final root = const FileDialogRootOpenDal(service: webDavService);
      final rootLocation = FileDialogLocation(root: root, path: '');
      final subLocation = FileDialogLocation(root: root, path: 'music');
      var localPlacesCalled = false;
      FileDialogResult? accepted;

      final controller = FileDialogController(
        options: FileDialogOptions(
          mode: FileDialogMode.pickFolder,
          initialFolder: rootLocation,
        ),
        backend: FileDialogBackend(
          listPlaces: () async {
            localPlacesCalled = true;
            return const ListFileDialogPlacesResponse(
              pinned: [],
              folders: [],
              volumes: [],
            );
          },
          resolve: (typed, current) async => ResolveFileDialogPathResponse(
            location: FileDialogLocation(root: root, path: typed),
            target: FileDialogPathTarget.folder,
          ),
          listFolder: (location) async {
            if (location == rootLocation) {
              return [
                FileDialogEntry(
                  name: 'music',
                  location: subLocation,
                  kind: FileDialogEntryKind.folder,
                  size: Uint64(BigInt.zero),
                  hidden: false,
                ),
              ];
            }
            return const [];
          },
          createFolder: (parent, name) => throw UnimplementedError(),
          rename: (location, name) => throw UnimplementedError(),
        ),
        onAccept: (result) => accepted = result,
        onNotice: (_) async {},
        confirmReplace: (_) async => false,
      );
      addTearDown(controller.dispose);

      await controller.start();
      await Future<void>.delayed(Duration.zero);

      expect(localPlacesCalled, isFalse);
      expect(controller.places, isNotNull);
      expect(controller.places!.pinned, isEmpty);
      expect(controller.places!.folders, isEmpty);
      expect(controller.places!.volumes, hasLength(1));
      expect(controller.places!.volumes.single.label, 'dav.example.com');
      expect(controller.places!.volumes.single.location, rootLocation);

      // Selecting the root folder directly returns path ''.
      await controller.submit();
      expect(accepted, isNotNull);
      expect(accepted!.location, rootLocation);

      // Navigating into a subfolder updates current and supports picking it.
      await controller.navigate(subLocation);
      expect(controller.current, subLocation);
      await controller.submit();
      expect(accepted!.location, subLocation);

      // Verify SettingsManager never persisted the last folder or any secrets.
      final savedLastFolder = await SettingsManager()
          .getValue<Map<dynamic, dynamic>>('file_dialog_last_folder');
      expect(savedLastFolder, isNull);
      for (final value in storage.values) {
        expect(value, isNot(contains('super-secret-password')));
      }
    },
  );

  test(
    'FileDialogController never persists S3 credentials and enforces read-only operations',
    () async {
      const root = FileDialogRootOpenDal(service: s3Service);
      const rootLocation = FileDialogLocation(root: root, path: '');
      const subLocation = FileDialogLocation(root: root, path: 'albums');
      var createCalled = false;
      var renameCalled = false;

      final controller = FileDialogController(
        options: const FileDialogOptions(
          mode: FileDialogMode.pickFolder,
          initialFolder: rootLocation,
        ),
        backend: FileDialogBackend(
          listPlaces: () async => const ListFileDialogPlacesResponse(
            pinned: [],
            folders: [],
            volumes: [],
          ),
          resolve: (typed, current) async => ResolveFileDialogPathResponse(
            location: FileDialogLocation(root: root, path: typed),
            target: FileDialogPathTarget.folder,
          ),
          listFolder: (location) async => [
            FileDialogEntry(
              name: 'albums',
              location: subLocation,
              kind: FileDialogEntryKind.folder,
              size: Uint64(BigInt.zero),
              hidden: false,
            ),
          ],
          createFolder: (parent, name) async {
            createCalled = true;
            return subLocation;
          },
          rename: (location, name) async {
            renameCalled = true;
            return subLocation;
          },
        ),
        onAccept: (_) {},
        onNotice: (_) async {},
        confirmReplace: (_) async => false,
      );
      addTearDown(controller.dispose);

      await controller.start();
      await Future<void>.delayed(Duration.zero);

      expect(controller.visibleEntries, hasLength(1));
      controller.select(controller.visibleEntries.single.location);

      await controller.createFolder('New folder');
      controller.startRename();

      expect(createCalled, isFalse);
      expect(renameCalled, isFalse);
      expect(controller.renaming, isNull);

      final savedLastFolder = await SettingsManager()
          .getValue<Map<dynamic, dynamic>>('file_dialog_last_folder');
      expect(savedLastFolder, isNull);
      for (final value in storage.values) {
        expect(value, isNot(contains('AKIAEXAMPLE')));
        expect(value, isNot(contains('s3-super-secret-key')));
      }
    },
  );

  testWidgets(
    'FileDialogWindow disables New folder, Rename, and Ctrl+Shift+N on OpenDAL roots',
    (tester) async {
      tester.view.physicalSize = const Size(1280, 800);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);

      const root = FileDialogRootOpenDal(service: s3Service);
      const rootLocation = FileDialogLocation(root: root, path: '');
      const subLocation = FileDialogLocation(root: root, path: 'albums');
      var createCalled = false;
      var renameCalled = false;

      final backend = FileDialogBackend(
        listPlaces: () async => const ListFileDialogPlacesResponse(
          pinned: [],
          folders: [],
          volumes: [],
        ),
        resolve: (typed, current) async => ResolveFileDialogPathResponse(
          location: FileDialogLocation(root: root, path: typed),
          target: FileDialogPathTarget.folder,
        ),
        listFolder: (location) async => [
          FileDialogEntry(
            name: 'albums',
            location: subLocation,
            kind: FileDialogEntryKind.folder,
            size: Uint64(BigInt.zero),
            hidden: false,
          ),
        ],
        createFolder: (parent, name) async {
          createCalled = true;
          return subLocation;
        },
        rename: (location, name) async {
          renameCalled = true;
          return subLocation;
        },
      );

      final thumbnails = FileDialogThumbnails(fetch: (_, _) async => null);
      addTearDown(thumbnails.dispose);

      await tester.pumpWidget(
        ChangeNotifierProvider<ResponsiveProvider>.value(
          value: _TestResponsive(),
          child: FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: FileDialogWindow(
              options: const FileDialogOptions(
                mode: FileDialogMode.pickFolder,
                initialFolder: rootLocation,
              ),
              close: (_) {},
              backend: backend,
              thumbnails: thumbnails,
            ),
          ),
        ),
      );
      final controller = tester
          .state<FileDialogWindowState>(find.byType(FileDialogWindow))
          .controller;
      for (var turn = 0; turn < 50; turn++) {
        if (controller.hasEntries && controller.places != null) break;
        await tester.runAsync(() => Future<void>.delayed(Duration.zero));
        await tester.pump();
      }
      await tester.pumpAndSettle();
      expect(controller.current, rootLocation);
      expect(controller.visibleEntries, hasLength(1));

      // Toolbar New folder button is disabled.
      final newFolderButton = tester.widget<Button>(
        find.ancestor(
          of: find.text('New folder'),
          matching: find.byType(Button),
        ),
      );
      expect(newFolderButton.onPressed, isNull);

      // Ctrl+Shift+N is a no-op.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pumpAndSettle();
      expect(createCalled, isFalse);

      // Item context menu disables Rename (tapping it is a no-op).
      await tester.tap(
        find.text('albums').first,
        buttons: kSecondaryMouseButton,
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(find.text('Rename'), findsOneWidget);
      await tester.tap(find.text('Rename'));
      await tester.pumpAndSettle();
      expect(renameCalled, isFalse);
      expect(controller.renaming, isNull);
      expect(find.text('Rename'), findsOneWidget);

      // Dismiss item menu and open folder context menu.
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      final menuTarget = tester.getRect(find.byType(FileDialogItemsView));
      await tester.tapAt(
        Offset(menuTarget.right - 20, menuTarget.bottom - 20),
        buttons: kSecondaryMouseButton,
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(find.text('New folder'), findsNWidgets(2));
      await tester.tap(find.text('New folder').last);
      await tester.pumpAndSettle();
      expect(createCalled, isFalse);
      expect(find.text('New folder'), findsNWidgets(2));
    },
  );
}
