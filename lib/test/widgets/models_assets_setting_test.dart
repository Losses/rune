import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/screens/settings_laboratory/widgets/settings/offline_data_source_settings.dart';
import 'package:rune/screens/settings_system/widgets/models_assets_setting.dart';
import 'package:rune/utils/api/assets.dart';
import 'package:rune/widgets/settings/settings_action_block.dart';
import 'package:rune/widgets/settings/settings_box_combo_box.dart';
import 'package:rune/widgets/settings/settings_group.dart';
import 'package:rune/widgets/settings/settings_scroll_view.dart';

class _FakeAssetsApi implements AssetsApi {
  _FakeAssetsApi({
    required this.assets,
    this.sourceMode = AssetManifestSourceMode.defaultSource,
    this.manifestUrl =
        'https://github.com/Losses/rune-assets/releases/latest/download/manifest.json',
    this.hasManifest = false,
    this.totalExternalBytes = 0,
  });

  final StreamController<AssetDownloadProgressEvent> progressController =
      StreamController<AssetDownloadProgressEvent>.broadcast();

  AssetManifestSourceMode sourceMode;
  String? manifestUrl;
  bool hasManifest;
  int totalExternalBytes;
  List<AssetStatusEntry> assets;

  final List<(AssetManifestSourceMode, String?)> setUrlCalls = [];
  final List<String> downloadCalls = [];
  final List<String> cancelCalls = [];
  final List<String> removeCalls = [];

  Completer<ListAssetsResponse>? pendingList;
  Completer<RefreshAssetManifestResponse>? pendingRefresh;
  Completer<DownloadAssetResponse>? pendingDownload;
  Object? nextListError;
  Object? nextError;
  Object? nextRefreshError;
  int listCalls = 0;
  int refreshCalls = 0;

  void dispose() {
    unawaited(progressController.close());
  }

  @override
  Stream<AssetDownloadProgressEvent> get progressStream =>
      progressController.stream;

  @override
  Future<ListAssetsResponse> listAssets() async {
    listCalls++;
    if (pendingList != null) {
      final completer = pendingList!;
      pendingList = null;
      return completer.future;
    }
    if (nextListError != null) {
      final err = nextListError!;
      nextListError = null;
      throw err;
    }
    return ListAssetsResponse(
      sourceMode: sourceMode,
      manifestUrl: manifestUrl,
      hasManifest: hasManifest,
      totalExternalBytes: Uint64.fromBigInt(BigInt.from(totalExternalBytes)),
      assets: List<AssetStatusEntry>.of(assets),
    );
  }

  @override
  Future<SetAssetManifestUrlResponse> setAssetManifestUrl({
    required AssetManifestSourceMode sourceMode,
    String? url,
  }) async {
    setUrlCalls.add((sourceMode, url));
    if (nextError != null) {
      final err = nextError!;
      nextError = null;
      throw err;
    }
    this.sourceMode = sourceMode;
    switch (sourceMode) {
      case AssetManifestSourceMode.defaultSource:
        manifestUrl =
            'https://github.com/Losses/rune-assets/releases/latest/download/manifest.json';
      case AssetManifestSourceMode.custom:
        manifestUrl = url?.trim();
      case AssetManifestSourceMode.disabled:
        manifestUrl = null;
        hasManifest = false;
    }
    return SetAssetManifestUrlResponse(
      sourceMode: sourceMode,
      manifestUrl: manifestUrl,
    );
  }

  @override
  Future<RefreshAssetManifestResponse> refreshAssetManifest() async {
    refreshCalls++;
    if (pendingRefresh != null) {
      final completer = pendingRefresh!;
      pendingRefresh = null;
      return completer.future;
    }
    if (nextRefreshError != null) {
      final err = nextRefreshError!;
      nextRefreshError = null;
      throw err;
    }
    if (nextError != null) {
      final err = nextError!;
      nextError = null;
      throw err;
    }
    hasManifest = true;
    return RefreshAssetManifestResponse(
      sourceMode: sourceMode,
      manifestUrl: manifestUrl,
      hasManifest: hasManifest,
      totalExternalBytes: Uint64.fromBigInt(BigInt.from(totalExternalBytes)),
      assets: List<AssetStatusEntry>.of(assets),
    );
  }

  @override
  Future<DownloadAssetResponse> downloadAsset(String assetId) async {
    downloadCalls.add(assetId);
    if (pendingDownload != null) {
      final completer = pendingDownload!;
      pendingDownload = null;
      return completer.future;
    }
    if (nextError != null) {
      final err = nextError!;
      nextError = null;
      throw err;
    }
    final idx = assets.indexWhere((a) => a.id == assetId);
    final current = assets[idx];
    final size =
        current.manifestSizeBytes ?? Uint64.fromBigInt(BigInt.from(10400751));
    final diskSize = Uint64.fromBigInt(BigInt.from(47528959));
    final updated = AssetStatusEntry(
      id: current.id,
      activeSource: AssetActiveSource.external,
      installedExternally: true,
      installedVersion: current.manifestVersion ?? 'ipadic-7.4.3',
      installedSha256: current.manifestSha256 ?? 'a' * 64,
      installedSizeBytes: size,
      installedDiskSizeBytes: diskSize,
      availableInManifest: true,
      manifestVersion: current.manifestVersion ?? 'ipadic-7.4.3',
      manifestSha256: current.manifestSha256 ?? 'a' * 64,
      manifestSizeBytes: size,
      updateAvailable: false,
      canDownload: false,
      downloadState: AssetDownloadState.completed,
      bytesDownloaded: size,
      totalBytes: size,
      lastError: null,
    );
    assets = List<AssetStatusEntry>.of(assets)..[idx] = updated;
    totalExternalBytes = assets
        .where((a) => a.installedExternally)
        .fold<int>(
          0,
          (sum, a) =>
              sum +
              (a.installedDiskSizeBytes?.toInt() ??
                  a.installedSizeBytes?.toInt() ??
                  0),
        );
    return DownloadAssetResponse(
      asset: updated,
      totalExternalBytes: Uint64.fromBigInt(BigInt.from(totalExternalBytes)),
    );
  }

  @override
  Future<CancelAssetDownloadResponse> cancelAssetDownload(
    String assetId,
  ) async {
    cancelCalls.add(assetId);
    return CancelAssetDownloadResponse(cancelled: true);
  }

  @override
  Future<RemoveAssetResponse> removeAsset(String assetId) async {
    removeCalls.add(assetId);
    if (nextError != null) {
      final err = nextError!;
      nextError = null;
      throw err;
    }
    final idx = assets.indexWhere((a) => a.id == assetId);
    final current = assets[idx];
    final updated = AssetStatusEntry(
      id: current.id,
      activeSource: AssetActiveSource.none,
      installedExternally: false,
      installedVersion: null,
      installedSha256: null,
      installedSizeBytes: null,
      installedDiskSizeBytes: null,
      availableInManifest: current.availableInManifest,
      manifestVersion: current.manifestVersion,
      manifestSha256: current.manifestSha256,
      manifestSizeBytes: current.manifestSizeBytes,
      updateAvailable: false,
      canDownload: sourceMode != AssetManifestSourceMode.disabled,
      downloadState: AssetDownloadState.idle,
      bytesDownloaded: Uint64.fromBigInt(BigInt.zero),
      totalBytes: current.manifestSizeBytes,
      lastError: null,
    );
    assets = List<AssetStatusEntry>.of(assets)..[idx] = updated;
    totalExternalBytes = assets
        .where((a) => a.installedExternally)
        .fold<int>(
          0,
          (sum, a) =>
              sum +
              (a.installedDiskSizeBytes?.toInt() ??
                  a.installedSizeBytes?.toInt() ??
                  0),
        );
    return RemoveAssetResponse(
      removed: true,
      asset: updated,
      totalExternalBytes: Uint64.fromBigInt(BigInt.from(totalExternalBytes)),
    );
  }
}

AssetStatusEntry _entry(
  String id, {
  AssetActiveSource source = AssetActiveSource.embedded,
  bool installed = false,
  String? installedVersion,
  int? installedSize,
  int? installedDiskSize,
  bool inManifest = false,
  String? manifestVersion,
  int? manifestSize,
  bool updateAvailable = false,
  bool? canDownload,
  AssetDownloadState state = AssetDownloadState.idle,
  int downloaded = 0,
  int? total,
  String? lastError,
}) {
  final isActive =
      state == AssetDownloadState.connecting ||
      state == AssetDownloadState.downloading ||
      state == AssetDownloadState.verifying ||
      state == AssetDownloadState.extracting;
  final effectiveCanDownload =
      canDownload ?? (!isActive && (updateAvailable || inManifest));
  return AssetStatusEntry(
    id: id,
    activeSource: source,
    installedExternally: installed,
    installedVersion: installedVersion,
    installedSha256: installed ? 'a' * 64 : null,
    installedSizeBytes: installedSize == null
        ? null
        : Uint64.fromBigInt(BigInt.from(installedSize)),
    installedDiskSizeBytes: installedDiskSize == null
        ? null
        : Uint64.fromBigInt(BigInt.from(installedDiskSize)),
    availableInManifest: inManifest,
    manifestVersion: manifestVersion,
    manifestSha256: inManifest ? 'b' * 64 : null,
    manifestSizeBytes: manifestSize == null
        ? null
        : Uint64.fromBigInt(BigInt.from(manifestSize)),
    updateAvailable: updateAvailable,
    canDownload: effectiveCanDownload,
    downloadState: state,
    bytesDownloaded: Uint64.fromBigInt(BigInt.from(downloaded)),
    totalBytes: total == null ? null : Uint64.fromBigInt(BigInt.from(total)),
    lastError: lastError,
  );
}

/// Real out-of-the-box default state: IPADIC is external-by-default (ready to
/// download before any manifest fetch), Audio analysis is built-in.
List<AssetStatusEntry> _defaultOutOfBoxAssets() => [
  _entry('ipadic', source: AssetActiveSource.none, canDownload: true),
  _entry(
    'semantic-tone-285d',
    source: AssetActiveSource.embedded,
    canDownload: false,
  ),
  _entry(
    'semantic-tone-sae',
    source: AssetActiveSource.none,
    canDownload: false,
  ),
  _entry(
    'semantic-tone-clap',
    source: AssetActiveSource.none,
    canDownload: false,
  ),
];

Future<void> _loadOptionalTestFonts() async {
  final candidates = <String>[];
  final envDir = Platform.environment['RUNE_TEST_FONTS_DIR'];
  if (envDir != null && envDir.isNotEmpty) {
    candidates.add(envDir);
  }
  final flutterRoot = Platform.environment['FLUTTER_ROOT'];
  if (flutterRoot != null && flutterRoot.isNotEmpty) {
    candidates.add('$flutterRoot/bin/cache/artifacts/material_fonts');
  }
  final execFile = File(Platform.resolvedExecutable);
  final binDir = execFile.parent.parent.parent.parent.parent;
  candidates.add('${binDir.path}/artifacts/material_fonts');
  candidates.add('${binDir.path}/cache/artifacts/material_fonts');

  for (final dir in candidates) {
    final regular = File('$dir/Roboto-Regular.ttf');
    final medium = File('$dir/Roboto-Medium.ttf');
    final bold = File('$dir/Roboto-Bold.ttf');
    if (!regular.existsSync()) continue;
    final loader = FontLoader('Roboto');
    loader.addFont(regular.readAsBytes().then((b) => ByteData.sublistView(b)));
    if (medium.existsSync()) {
      loader.addFont(medium.readAsBytes().then((b) => ByteData.sublistView(b)));
    }
    if (bold.existsSync()) {
      loader.addFont(bold.readAsBytes().then((b) => ByteData.sublistView(b)));
    }
    await loader.load();
    break;
  }

  final fluentFamily = FluentIcons.chevron_down.fontFamily ?? 'FluentIcons';
  final pubCache =
      Platform.environment['PUB_CACHE'] ??
      '${Platform.environment['HOME'] ?? ''}/.pub-cache';
  Uint8List? bytes;
  try {
    final data = await rootBundle.load(
      'packages/fluent_ui/fonts/FluentIcons.ttf',
    );
    bytes = data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
  } catch (_) {}
  if (bytes == null) {
    try {
      final hosted = Directory('$pubCache/hosted/pub.dev');
      if (hosted.existsSync()) {
        final dirs =
            hosted
                .listSync()
                .whereType<Directory>()
                .where((d) => d.path.split('/').last.startsWith('fluent_ui-'))
                .toList()
              ..sort((a, b) => b.path.compareTo(a.path));
        for (final d in dirs) {
          final f = File('${d.path}/fonts/FluentIcons.ttf');
          if (f.existsSync()) {
            bytes = await f.readAsBytes();
            break;
          }
        }
      }
    } catch (_) {}
  }
  if (bytes != null) {
    for (final registeredName in {
      fluentFamily,
      'packages/fluent_ui/$fluentFamily',
    }) {
      try {
        final loader = FontLoader(registeredName)
          ..addFont(Future.value(ByteData.sublistView(bytes)));
        await loader.load();
      } catch (_) {}
    }
  }
}

Widget _wrapSystemApp({
  required List<Widget> children,
  required GlobalKey captureKey,
  required Brightness brightness,
}) {
  final isDark = brightness == Brightness.dark;
  final themeData = FluentThemeData(
    brightness: brightness,
    fontFamily: 'Roboto',
    accentColor: Colors.blue,
  );
  return MultiProvider(
    providers: [
      ChangeNotifierProvider<ScreenSizeProvider>(
        create: (_) => ScreenSizeProvider.withWriter(
          null,
          (_) async {},
          persistenceEnabled: false,
        ),
      ),
      ChangeNotifierProxyProvider<ScreenSizeProvider, ResponsiveProvider>(
        create: (context) => ResponsiveProvider(
          context.read<ScreenSizeProvider>(),
          () async => null,
        ),
        update: (_, _, previous) => previous!,
      ),
    ],
    child: FluentApp(
      debugShowCheckedModeBanner: false,
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      locale: const Locale('en'),
      themeMode: isDark ? ThemeMode.dark : ThemeMode.light,
      theme: brightness == Brightness.light
          ? themeData
          : FluentThemeData.light(),
      darkTheme: themeData,
      home: RepaintBoundary(
        key: captureKey,
        child: ColoredBox(
          color: themeData.scaffoldBackgroundColor,
          child: NavigationView(
            content: Padding(
              padding: const EdgeInsets.all(16),
              child: SettingsScrollView(children: children),
            ),
          ),
        ),
      ),
    ),
  );
}

List<Widget> _mockSystemGroup() => [
  SettingsGroup(
    title: 'System',
    children: [
      SettingsActionBlock(
        title: 'Language',
        subtitle: 'English',
        buttonLabel: 'Change language',
        onPressed: () {},
      ),
      SettingsBoxComboBox<String>(
        title: 'Performance level',
        subtitle: 'Balance analysis speed and power consumption.',
        value: 'balance',
        items: const [
          SettingsBoxComboBoxItem(value: 'balance', title: 'Balance'),
        ],
        onChanged: (_) {},
      ),
    ],
  ),
];

List<Widget> _mockLaboratoryGroup(_FakeAssetsApi api) => [
  SettingsGroup(
    title: 'System',
    children: [
      SettingsActionBlock(
        title: 'Database maintenance',
        subtitle: 'Compact local database and normalize cached covers.',
        buttonLabel: 'Run maintenance',
        onPressed: () {},
      ),
      SettingsActionBlock(
        title: 'Filesystem Self-Test',
        subtitle:
            'Pick a directory and diagnose the Dart / Rust / SAF file I/O layers on it.',
        buttonLabel: 'Run self-test',
        onPressed: () {},
      ),
      OfflineDataSourceSettings(api: api),
    ],
  ),
];

Future<void> _maybeCapture(
  WidgetTester tester,
  GlobalKey captureKey,
  String filename,
) async {
  final dir = Platform.environment['RUNE_CAPTURE_MODELS_UI_DIR'];
  if (dir == null || dir.isEmpty) return;
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 250));
  final boundary =
      captureKey.currentContext!.findRenderObject()! as RenderRepaintBoundary;
  final image = await tester.runAsync(() async {
    final rendered = await boundary.toImage(pixelRatio: 1.0);
    final data = await rendered.toByteData(format: ui.ImageByteFormat.png);
    rendered.dispose();
    return data!.buffer.asUint8List();
  });
  await tester.runAsync(() async {
    final outDir = Directory(dir);
    if (!outDir.existsSync()) {
      outDir.createSync(recursive: true);
    }
    File('${outDir.path}/$filename').writeAsBytesSync(image!);
  });
}

void main() {
  setUpAll(() async {
    await _loadOptionalTestFonts();
  });

  testWidgets(
    'default out-of-box state renders frameless SettingsBlocks with one-click Download',
    (tester) async {
      final api = _FakeAssetsApi(assets: _defaultOutOfBoxAssets());
      addTearDown(api.dispose);

      final key = GlobalKey();
      await tester.binding.setSurfaceSize(const Size(1000, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(1000, 720);
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
        return tester.binding.setSurfaceSize(null);
      });

      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: key,
          brightness: Brightness.dark,
          children: [
            ..._mockSystemGroup(),
            ModelsAssetsSetting(api: api),
          ],
        ),
      );
      await tester.pumpAndSettle();

      // Frameless native blocks: Japanese reading ready to download, Audio built-in.
      expect(find.bySemanticsLabel('Offline data'), findsOneWidget);
      expect(find.text('Japanese reading'), findsOneWidget);
      expect(
        find.text(
          'Sorts and searches Japanese titles by pronunciation. Download to enable offline support.',
        ),
        findsOneWidget,
      );
      expect(find.widgetWithText(FilledButton, 'Download'), findsOneWidget);
      expect(find.text('Audio analysis'), findsOneWidget);
      expect(
        find.text(
          'Analyzes mood and tone for mixes and recommendations. Built-in.',
        ),
        findsOneWidget,
      );

      // No ListTile.selectable cards, no Catalog updates section, no toasts.
      expect(find.byType(ListTile), findsNothing);
      expect(find.text('Catalog updates'), findsNothing);
      expect(find.text('Check for updates'), findsNothing);
      expect(find.text('Download all'), findsNothing);
      expect(find.text('Mood concepts'), findsNothing);
      expect(find.text('Text search index'), findsNothing);
      expect(
        find.byWidgetPredicate((w) => w.runtimeType.toString() == 'InfoBar'),
        findsNothing,
      );
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, key, 'desktop_dark_default.png');

      // Light theme default capture.
      final lightKey = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: lightKey,
          brightness: Brightness.light,
          children: [
            ..._mockSystemGroup(),
            ModelsAssetsSetting(api: api),
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, lightKey, 'desktop_light_default.png');
    },
  );

  testWidgets(
    'one-click Download transitions to live progress bar and then real disk size with Remove',
    (tester) async {
      final api = _FakeAssetsApi(assets: _defaultOutOfBoxAssets());
      addTearDown(api.dispose);
      final pending = Completer<DownloadAssetResponse>();
      api.pendingDownload = pending;

      await tester.binding.setSurfaceSize(const Size(1000, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(1000, 720);
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
        return tester.binding.setSurfaceSize(null);
      });

      final dlKey = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: dlKey,
          brightness: Brightness.dark,
          children: [
            ..._mockSystemGroup(),
            ModelsAssetsSetting(api: api),
          ],
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.widgetWithText(FilledButton, 'Download'));
      await tester.pump();
      expect(api.downloadCalls, ['ipadic']);

      api.progressController.add(
        AssetDownloadProgressEvent(
          assetId: 'ipadic',
          state: AssetDownloadState.downloading,
          bytesDownloaded: Uint64.fromBigInt(BigInt.from(4_368_315)),
          totalBytes: Uint64.fromBigInt(BigInt.from(10_400_751)),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 200));

      expect(
        find.textContaining('Downloading · 42% (4.2\u00A0MiB / 9.9\u00A0MiB)'),
        findsOneWidget,
      );
      expect(find.byType(ProgressBar), findsOneWidget);
      expect(find.text('Cancel'), findsOneWidget);
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, dlKey, 'desktop_dark_downloading.png');

      // Zune 340px narrow screen downloading capture.
      await tester.binding.setSurfaceSize(const Size(340, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(340, 720);
      final zuneKey = GlobalKey();
      final zuneApi = _FakeAssetsApi(
        assets: [
          _entry(
            'ipadic',
            source: AssetActiveSource.none,
            inManifest: true,
            manifestSize: 10_400_751,
            state: AssetDownloadState.downloading,
            downloaded: 4_368_315,
            total: 10_400_751,
          ),
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
      );
      addTearDown(zuneApi.dispose);
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: zuneKey,
          brightness: Brightness.dark,
          children: [ModelsAssetsSetting(api: zuneApi)],
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 200));
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, zuneKey, 'zune_340_dark_downloading.png');

      // Back to desktop for downloaded state with real uncompressed disk size.
      await tester.binding.setSurfaceSize(const Size(1000, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(1000, 720);
      final downloadedApi = _FakeAssetsApi(
        totalExternalBytes: 47_528_959,
        assets: [
          _entry(
            'ipadic',
            source: AssetActiveSource.external,
            installed: true,
            installedVersion: 'ipadic-7.4.3',
            installedSize: 10_400_751,
            installedDiskSize: 47_528_959,
            inManifest: true,
            manifestVersion: 'ipadic-7.4.3',
            manifestSize: 10_400_751,
            canDownload: false,
          ),
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
      );
      addTearDown(downloadedApi.dispose);
      final doneKey = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: doneKey,
          brightness: Brightness.dark,
          children: [
            ..._mockSystemGroup(),
            ModelsAssetsSetting(api: downloadedApi),
          ],
        ),
      );
      await tester.pumpAndSettle();

      expect(
        find.text(
          'Sorts and searches Japanese titles by pronunciation. Downloaded · 45.3\u00A0MiB on disk.',
        ),
        findsOneWidget,
      );
      expect(find.widgetWithText(Button, 'Remove'), findsOneWidget);
      expect(find.widgetWithText(FilledButton, 'Download'), findsNothing);
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, doneKey, 'desktop_dark_downloaded.png');

      // Complete original pending completer cleanly so no leaked future lingers.
      pending.complete(
        DownloadAssetResponse(
          asset: downloadedApi.assets.first,
          totalExternalBytes: Uint64.fromBigInt(BigInt.from(47_528_959)),
        ),
      );
    },
  );

  testWidgets(
    'failed download shows Retry and hides raw error behind Details',
    (tester) async {
      final api = _FakeAssetsApi(
        hasManifest: true,
        assets: [
          _entry(
            'ipadic',
            source: AssetActiveSource.none,
            inManifest: true,
            manifestSize: 10_400_751,
            state: AssetDownloadState.failed,
            canDownload: true,
            lastError: 'Checksum mismatch: expected abcdef got 123456',
          ),
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
      );
      addTearDown(api.dispose);

      final key = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: key,
          brightness: Brightness.dark,
          children: [ModelsAssetsSetting(api: api)],
        ),
      );
      await tester.pumpAndSettle();

      expect(find.textContaining('Download failed.'), findsOneWidget);
      expect(find.textContaining('Checksum mismatch'), findsNothing);
      expect(find.widgetWithText(FilledButton, 'Retry'), findsOneWidget);
      expect(find.widgetWithText(Button, 'Details'), findsOneWidget);
      expect(
        find.byWidgetPredicate((w) => w.runtimeType.toString() == 'InfoBar'),
        findsNothing,
      );

      await tester.tap(find.text('Details'));
      await tester.pumpAndSettle();
      expect(find.byType(ContentDialog), findsOneWidget);
      await tester.tap(find.text('Technical details'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Checksum mismatch'), findsOneWidget);
    },
  );

  testWidgets(
    'remove requires confirmation dialog and restores Download button',
    (tester) async {
      final api = _FakeAssetsApi(
        totalExternalBytes: 47_528_959,
        assets: [
          _entry(
            'ipadic',
            source: AssetActiveSource.external,
            installed: true,
            installedVersion: 'ipadic-7.4.3',
            installedSize: 10_400_751,
            installedDiskSize: 47_528_959,
            canDownload: false,
          ),
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
      );
      addTearDown(api.dispose);

      final key = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: key,
          brightness: Brightness.dark,
          children: [ModelsAssetsSetting(api: api)],
        ),
      );
      await tester.pumpAndSettle();

      await tester.tap(find.text('Remove'));
      await tester.pumpAndSettle();
      expect(find.text('Remove offline data?'), findsOneWidget);

      await tester.tap(find.widgetWithText(FilledButton, 'Remove'));
      await tester.pumpAndSettle();
      expect(api.removeCalls, ['ipadic']);
      expect(find.widgetWithText(FilledButton, 'Download'), findsOneWidget);
    },
  );

  testWidgets('disabled mode hides Download button and explains state', (
    tester,
  ) async {
    final api = _FakeAssetsApi(
      sourceMode: AssetManifestSourceMode.disabled,
      manifestUrl: null,
      assets: [
        _entry('ipadic', source: AssetActiveSource.none, canDownload: false),
        _entry(
          'semantic-tone-285d',
          source: AssetActiveSource.embedded,
          canDownload: false,
        ),
      ],
    );
    addTearDown(api.dispose);

    final key = GlobalKey();
    await tester.pumpWidget(
      _wrapSystemApp(
        captureKey: key,
        brightness: Brightness.dark,
        children: [ModelsAssetsSetting(api: api)],
      ),
    );
    await tester.pumpAndSettle();

    expect(
      find.text(
        'Sorts and searches Japanese titles by pronunciation. Offline downloads are disabled.',
      ),
      findsOneWidget,
    );
    expect(find.widgetWithText(FilledButton, 'Download'), findsNothing);
    expect(find.widgetWithText(Button, 'Remove'), findsNothing);
  });

  testWidgets(
    'laboratory OfflineDataSourceSettings supports Default, Custom, Disabled, and Check for updates',
    (tester) async {
      final api = _FakeAssetsApi(assets: _defaultOutOfBoxAssets());
      addTearDown(api.dispose);

      await tester.binding.setSurfaceSize(const Size(1000, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(1000, 720);
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
        return tester.binding.setSurfaceSize(null);
      });

      final labKey = GlobalKey();
      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: labKey,
          brightness: Brightness.dark,
          children: _mockLaboratoryGroup(api),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Offline data source'), findsOneWidget);
      expect(find.text('Default (Losses/rune-assets)'), findsOneWidget);
      expect(find.text('Configure'), findsOneWidget);
      expect(find.text('Check for updates'), findsOneWidget);
      expect(tester.takeException(), isNull);
      await _maybeCapture(tester, labKey, 'laboratory_dark_source.png');

      // Manual Check for updates triggers refresh.
      await tester.tap(find.text('Check for updates'));
      await tester.pumpAndSettle();
      expect(api.refreshCalls, 1);

      // Configure Custom HTTPS URL.
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byType(TextBox),
        'https://assets.example.com/manifest.json',
      );
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();

      expect(api.setUrlCalls.last, (
        AssetManifestSourceMode.custom,
        'https://assets.example.com/manifest.json',
      ));
      expect(
        find.text('https://assets.example.com/manifest.json'),
        findsOneWidget,
      );

      // Disable hides Check for updates.
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Disable'));
      await tester.pumpAndSettle();

      expect(api.setUrlCalls.last, (AssetManifestSourceMode.disabled, null));
      expect(find.text('Offline only'), findsOneWidget);
      expect(find.text('Check for updates'), findsNothing);

      // Use default restores default catalog and Check for updates.
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Use default'));
      await tester.pumpAndSettle();

      expect(api.setUrlCalls.last, (
        AssetManifestSourceMode.defaultSource,
        null,
      ));
      expect(find.text('Default (Losses/rune-assets)'), findsOneWidget);
      expect(find.text('Check for updates'), findsOneWidget);

      // 340pt narrow viewport dialog layout must not overflow (including with soft keyboard).
      await tester.binding.setSurfaceSize(const Size(340, 720));
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(340, 720);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      expect(find.text('Use default'), findsOneWidget);
      expect(find.text('Disable'), findsOneWidget);
      expect(find.text('Cancel'), findsOneWidget);
      expect(find.text('Save'), findsOneWidget);
      expect(tester.takeException(), isNull);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();

      // Disabled mode + empty Save must preserve Disabled (never silently revert to defaultSource).
      await tester.binding.setSurfaceSize(const Size(1000, 720));
      tester.view.physicalSize = const Size(1000, 720);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Disable'));
      await tester.pumpAndSettle();
      expect(api.setUrlCalls.last, (AssetManifestSourceMode.disabled, null));

      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Save'));
      await tester.pumpAndSettle();
      expect(api.setUrlCalls.last, (AssetManifestSourceMode.disabled, null));
      expect(find.text('Offline only'), findsOneWidget);
      expect(tester.takeException(), isNull);

      // 340pt narrow viewport with soft keyboard viewInsets.bottom = 260 keeps dialog reachable.
      await tester.binding.setSurfaceSize(const Size(340, 720));
      tester.view.physicalSize = const Size(340, 720);
      tester.view.viewInsets = const FakeViewPadding(bottom: 260);
      addTearDown(tester.view.resetViewInsets);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Configure'));
      await tester.pumpAndSettle();
      expect(find.text('Cancel'), findsOneWidget);
      expect(find.text('Save'), findsOneWidget);
      expect(tester.takeException(), isNull);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
    },
  );

  testWidgets(
    'laboratory OfflineDataSourceSettings shows load error with Retry and disables Configure until loaded',
    (tester) async {
      final api = _FakeAssetsApi(
        assets: [
          _entry('ipadic', source: AssetActiveSource.none, canDownload: false),
        ],
        sourceMode: AssetManifestSourceMode.custom,
        manifestUrl: 'https://mirror.example.com/manifest.json',
      )..nextListError = StateError('backend warming up');
      addTearDown(api.dispose);

      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: GlobalKey(),
          brightness: Brightness.dark,
          children: [OfflineDataSourceSettings(api: api)],
        ),
      );
      await tester.pumpAndSettle();

      // Failed load must NOT claim DefaultSource and must disable Configure until loaded.
      expect(find.text('Default (Losses/rune-assets)'), findsNothing);
      expect(find.text('Retry'), findsOneWidget);
      final configureBtn = tester.widget<Button>(
        find.widgetWithText(Button, 'Configure'),
      );
      expect(configureBtn.onPressed, isNull);
      expect(find.text('Check for updates'), findsNothing);

      // Tapping Retry loads the real saved custom source and re-enables Configure.
      await tester.tap(find.text('Retry'));
      await tester.pumpAndSettle();

      expect(
        find.text('https://mirror.example.com/manifest.json'),
        findsOneWidget,
      );
      expect(find.text('Retry'), findsNothing);
      final enabledConfigureBtn = tester.widget<Button>(
        find.widgetWithText(Button, 'Configure'),
      );
      expect(enabledConfigureBtn.onPressed, isNotNull);
    },
  );

  testWidgets(
    'delayed stale listAssets response does not overwrite active retry progress or hide Cancel',
    (tester) async {
      final failedIpadic = _entry(
        'ipadic',
        source: AssetActiveSource.none,
        canDownload: true,
        state: AssetDownloadState.failed,
        lastError: 'timeout',
      );
      final api = _FakeAssetsApi(
        assets: [
          failedIpadic,
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
      );
      addTearDown(api.dispose);

      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: GlobalKey(),
          brightness: Brightness.dark,
          children: [ModelsAssetsSetting(api: api)],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Retry'), findsOneWidget);

      // Another asset's terminal event triggers a slow listAssets() whose snapshot still has
      // IPADIC in `failed`.
      final delayedList = Completer<ListAssetsResponse>();
      api.pendingList = delayedList;
      api.progressController.add(
        AssetDownloadProgressEvent(
          assetId: 'semantic-tone-285d',
          state: AssetDownloadState.completed,
          bytesDownloaded: Uint64.fromBigInt(BigInt.zero),
          totalBytes: null,
        ),
      );
      await tester.pump();

      // Meanwhile user retries IPADIC and `connecting` arrives BEFORE the delayed list returns.
      api.progressController.add(
        AssetDownloadProgressEvent(
          assetId: 'ipadic',
          state: AssetDownloadState.connecting,
          bytesDownloaded: Uint64.fromBigInt(BigInt.zero),
          totalBytes: null,
        ),
      );
      await tester.pump();
      expect(find.text('Cancel'), findsOneWidget);

      // Now deliver the stale listAssets() response showing IPADIC as `failed`.
      delayedList.complete(
        ListAssetsResponse(
          sourceMode: api.sourceMode,
          manifestUrl: api.manifestUrl,
          hasManifest: api.hasManifest,
          totalExternalBytes: Uint64.fromBigInt(BigInt.zero),
          assets: [
            failedIpadic,
            _entry(
              'semantic-tone-285d',
              source: AssetActiveSource.embedded,
              canDownload: false,
            ),
          ],
        ),
      );
      await tester.pump();

      // Active retry must NOT be reverted to `failed`, Cancel stays visible, and subsequent
      // `downloading` progress continues updating.
      expect(find.text('Cancel'), findsOneWidget);
      api.progressController.add(
        AssetDownloadProgressEvent(
          assetId: 'ipadic',
          state: AssetDownloadState.downloading,
          bytesDownloaded: Uint64.fromBigInt(BigInt.from(4 * 1024 * 1024)),
          totalBytes: Uint64.fromBigInt(BigInt.from(10 * 1024 * 1024)),
        ),
      );
      await tester.pump();
      expect(find.text('Cancel'), findsOneWidget);
      expect(find.textContaining('40%'), findsOneWidget);
    },
  );

  testWidgets(
    'failed remove reloads asset status so deactivated asset exposes Download recovery',
    (tester) async {
      final installedActive = _entry(
        'ipadic',
        source: AssetActiveSource.external,
        installed: true,
        installedVersion: 'ipadic-7.4.3',
        installedSize: 10400751,
        installedDiskSize: 47528959,
        inManifest: true,
        manifestVersion: 'ipadic-7.4.3',
        manifestSize: 10400751,
        canDownload: false,
      );
      final api = _FakeAssetsApi(
        assets: [
          installedActive,
          _entry(
            'semantic-tone-285d',
            source: AssetActiveSource.embedded,
            canDownload: false,
          ),
        ],
        hasManifest: true,
        totalExternalBytes: 47528959,
      );
      addTearDown(api.dispose);

      await tester.pumpWidget(
        _wrapSystemApp(
          captureKey: GlobalKey(),
          brightness: Brightness.dark,
          children: [ModelsAssetsSetting(api: api)],
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Remove'), findsOneWidget);
      expect(find.text('Download'), findsNothing);

      // Simulate removal deactivating the dictionary before failing on directory deletion:
      // backend now reports installedExternally=true, activeSource=none, canDownload=true.
      api.assets[0] = _entry(
        'ipadic',
        source: AssetActiveSource.none,
        installed: true,
        installedVersion: 'ipadic-7.4.3',
        installedSize: 10400751,
        installedDiskSize: 47528959,
        inManifest: true,
        manifestVersion: 'ipadic-7.4.3',
        manifestSize: 10400751,
        canDownload: true,
      );
      api.nextError = StateError('permission denied');

      await tester.tap(find.text('Remove'));
      await tester.pumpAndSettle();
      // Confirm in the modal dialog.
      await tester.tap(find.text('Remove').last);
      await tester.pumpAndSettle();

      // Dismiss the error dialog; refreshed row must now expose Download for recovery.
      expect(find.textContaining('permission denied'), findsOneWidget);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      expect(find.text('Download'), findsOneWidget);
    },
  );
}
