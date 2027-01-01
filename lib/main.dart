import 'dart:io';
import 'dart:async';

import 'package:rinf/rinf.dart';
import 'package:provider/provider.dart';
import 'package:flutter/foundation.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:intl/intl_standalone.dart';
import 'package:system_theme/system_theme.dart';
import 'package:local_notifier/local_notifier.dart';
import 'package:flutter_acrylic/flutter_acrylic.dart';
import 'package:bitsdojo_window/bitsdojo_window.dart';
import 'package:macos_window_utils/macos_window_utils.dart'
    show WindowManipulator;
import 'package:device_info_plus/device_info_plus.dart';
import 'package:flutter_fullscreen/flutter_fullscreen.dart';

import 'package:system_tray/system_tray.dart';

import 'l10n/app_localizations.dart';
import 'utils/blink_cursor_option.dart';
import 'utils/android_sync_foreground.dart';
import 'utils/profile_option.dart';
import 'utils/display_blank_option.dart';
import 'utils/l10n.dart';
import 'utils/api/close_library.dart';
import 'utils/api/ensure_node_initialized.dart';
import 'utils/api/request_failure.dart';
import 'utils/device_sign_in.dart';
import 'utils/library_sign_in.dart';
import 'utils/dialogs/failed_to_initialize_library.dart';
import 'utils/dialogs/information/error.dart';
import 'utils/dialogs/information/information.dart';
import 'utils/dialogs/notice_queue.dart';
import 'utils/dialogs/remote_reconnecting_dialog.dart';
import 'utils/dialogs/device_sign_in/device_sign_in_dialog.dart';
import 'utils/remote_connection_messages.dart';
import 'utils/share_sync_messages.dart';
import 'utils/peer_sync_notification.dart';
import 'utils/router/navigation.dart';
import 'utils/router/router_aware_flyout_controller.dart';
import 'utils/locale.dart';
import 'utils/linux_font.dart';
import 'utils/rune_log.dart';
import 'utils/platform.dart';
import 'utils/query_list.dart';
import 'utils/tray_manager.dart';
import 'utils/close_manager.dart';
import 'utils/settings_manager.dart';
import 'utils/update_color_mode.dart';
import 'utils/theme_color_manager.dart';
import 'utils/storage_key_manager.dart';
import 'utils/api/set_adaptive_switching_enabled.dart';
import 'utils/api/set_apple_music_visuals.dart';
import 'utils/api/set_mix_with_others.dart';
import 'utils/api/set_mix_visibility_config.dart';
import 'utils/api/set_roaming_config.dart';
import 'utils/api/operate_playback_with_mix_query.dart';
import 'utils/start_cafe_playback_after_open.dart';
import 'utils/recover_failed_startup_open.dart';
import 'utils/file_storage/mac_secure_manager.dart';
import 'utils/macos_window_control_button_manager.dart';
import 'widgets/playback_controller/constants/playback_controller_height.dart';
import 'widgets/playback_controller/native_spectrum_underlay.dart';

import 'config/theme.dart';
import 'config/routes.dart';
import 'config/app_title.dart';
import 'config/shortcuts.dart';

import 'widgets/app_viewport.dart';
import 'widgets/app_scale_shortcuts.dart';
import 'widgets/assistant/assistant_process.dart';
import 'widgets/assistant/assistant_cast.dart';
import 'widgets/assistant/assistant_switch.dart';
import 'widgets/assistant/assistant_window.dart';
import 'widgets/status_bar_style.dart';
import 'widgets/dismiss_keyboard_on_tap.dart';
import 'widgets/router/discovery_frame.dart';
import 'widgets/router/no_effect_page_route.dart';
import 'widgets/title_bar/window_frame.dart';
import 'widgets/title_bar/modal_route_observer.dart';
import 'widgets/title_bar/modal_window_drag_layer.dart';
import 'widgets/shortcuts/router_actions_manager.dart';
import 'widgets/ax_reveal/widgets/reveal_effect_context.dart';
import 'widgets/router/rune_with_navigation_bar_and_playback_controllor.dart';

import 'screens/settings_theme/constants/window_sizes.dart';

import 'bindings/bindings.dart';

import 'constants/configurations.dart';

import 'providers/app_scale.dart';
import 'providers/crash.dart';
import 'providers/remote_connection_loss.dart';
import 'providers/visualizer_scenes.dart';
import 'providers/visualizer_lab.dart';
import 'providers/visualizer_tier.dart';
import 'providers/volume.dart';
import 'providers/status.dart';
import 'providers/license.dart';
import 'providers/playlist.dart';
import 'providers/scrobble.dart';
import 'providers/broadcast.dart';
import 'providers/full_screen.dart';
import 'providers/history_scope.dart';
import 'providers/router_path.dart';
import 'providers/library_open_state.dart';
import 'providers/library_registry.dart';
import 'utils/dialogs/subsonic/subsonic_relogin_dialog.dart';
import 'utils/hosted_player/hosted_player.dart';
import 'utils/hosted_player/platform_hosts.dart';
import 'providers/library_home.dart';
import 'providers/library_manager.dart';
import 'providers/local_folder_picker.dart';
import 'providers/linux_custom_window_controls.dart';
import 'providers/playback_controller.dart';
import 'providers/controllers.dart';
import 'providers/renderer_attachment.dart';
import 'providers/request_capabilities.dart';
import 'providers/playing_item_capabilities.dart';
import 'providers/renderer_link_loss.dart';
import 'providers/library_share_sync.dart';
import 'providers/remote_library_reconnect.dart';
import 'providers/responsive_providers.dart';

import 'theme.dart';

late bool disableBrandingAnimation;
late String? initialPath;
late final LibraryRegistryProvider libraryRegistry;
// Whether startup opens a library: the development LIBRARY_PATH or the record open last.
late bool hasStartupLibrary;
bool isWindows11 = false;
late bool cafeMode;
String? _launchProfile;

void main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (!kIsWeb && (Platform.isAndroid || Platform.isIOS)) {
    PaintingBinding.instance.imageCache.maximumSizeBytes = 32 * 1024 * 1024;
    PaintingBinding.instance.imageCache.maximumSize = 200;
  }
  // The isolated desktop assistant: its own Flutter engine and window, driven
  // by the main process over stdin/stdout. No Rust hub, no tray, no library.
  if (arguments.contains('--assistant-window')) {
    await runAssistantWindowProcess();
    return;
  }
  PlatformDispatcher.instance.onError = (error, stack) {
    if (error is! RequestFailure) return false;
    if (error.needsServiceSignIn) return true;
    WidgetsBinding.instance.addPostFrameCallback(
      (_) => _noticeRequestFailure(error),
    );
    WidgetsBinding.instance.ensureVisualUpdate();
    return true;
  };
  if (Platform.isLinux) {
    try {
      await AcrylicShaderWarmUp(
        devicePixelRatio:
            WidgetsBinding
                .instance
                .platformDispatcher
                .implicitView
                ?.devicePixelRatio ??
            1.0,
        scaleFactors: AppScaleProvider.supportedPercentages
            .map((percentage) => percentage / 100)
            .toList(growable: false),
      ).execute();
    } catch (error) {
      warn$('Acrylic shader warm-up failed: $error');
    }
  }
  // Subscribe before initializing the node, which can start a replica pass
  // before the Flutter UI is mounted.
  final peerSyncNotification = PeerSyncNotification();
  await initializeRust(assignRustSignal);
  MediaServerStatusUpdated.rustSignalStream.listen((signal) {
    final failure = signal.message.startupFailure;
    if (failure != null) {
      _noticeMediaServerStartupFailure(failure);
    }
  });
  // Activate macOS security-scoped bookmarks before InitializeNodeRequest so
  // Rust startup (PlayerSession::new / restore_tagged) can access library paths.
  await MacSecureManager().completed;
  // Start device-level sharing and sync before any library is open. A
  // failure here is not fatal: library operations retry initialization lazily.
  await ensureNodeInitialized();

  appTheme.cursorBlinks = cursorBlinksAtLaunch(
    arguments,
    kIsWeb ? const {} : Platform.environment,
  );

  // The kiosk's flutter-pi switches the display off after a time without
  // input, and tells Flutter the app is paused while it is off.
  final blankAfter = blankAfterAtLaunch(
    kIsWeb ? const {} : Platform.environment,
  );
  if (blankAfter != null) {
    await DisplayBlanker.setBlankAfter(blankAfter);
  }

  final SettingsManager settingsManager = SettingsManager();
  _launchProfile = profileAtLaunch(arguments);
  StorageKeyManager.initialize(_launchProfile);
  await detectIosDevice();
  final appScale = AppScaleProvider(
    supportsAutomatic: supportsAutomaticScale(iosDevice),
    isIPad: iosDevice == IosDevice.iPad,
  );
  await appScale.initialize();

  final licenseProvider = LicenseProvider();
  await licenseProvider.initialized.future;

  info$(
    'Cached license: isStoreMode: ${licenseProvider.isStoreMode}, isPro: ${licenseProvider.isPro}',
  );

  if (!isHeadlessLinux) {
    await FullScreen.ensureInitialized();
  }

  // Product names can still report Windows 10 on Windows 11.
  if (Platform.isWindows) {
    try {
      final windowsInfo = await DeviceInfoPlugin().windowsInfo;
      isWindows11 = windowsInfo.buildNumber >= 22000;
    } catch (error) {
      warn$('Could not detect Windows backdrop support: $error');
    }

    // Use a painted background when Mica support cannot be established.
    if (!isWindows11) {
      appTheme.windowEffect = WindowEffect.solid;
    }
  }

  final colorModeFuture = settingsManager.getValue<String>(kColorModeKey);
  final themeColorFuture = settingsManager.getValue<int>(kThemeColorKey);
  final localeFuture = settingsManager.getValue<String>(kLocaleKey);
  final disableBrandingAnimationFuture = settingsManager.getValue<bool>(
    kDisableBrandingAnimationKey,
  );
  final cafeModeFuture = settingsManager.getValue<String>(kCafeModeKey);
  final linuxCustomWindowControlsFuture = Platform.isLinux
      ? settingsManager.getValue<bool>(kLinuxCustomWindowControlsKey)
      : Future<bool?>.value(false);
  final windowSizeModeFuture = settingsManager.getValue<String>(kWindowSizeKey);
  final rememberWindowSizeFuture = settingsManager.getValue<bool>(
    kRememberWindowSizeKey,
  );

  await Future.wait([
    colorModeFuture,
    themeColorFuture,
    localeFuture,
    disableBrandingAnimationFuture,
    cafeModeFuture,
    linuxCustomWindowControlsFuture,
    windowSizeModeFuture,
    rememberWindowSizeFuture,
  ]);

  final String? colorMode = await colorModeFuture;

  updateColorMode(colorMode);

  // Resolve the system accent before initializing theme color state.
  if (!kIsWeb &&
      [
        TargetPlatform.windows,
        TargetPlatform.android,
      ].contains(defaultTargetPlatform)) {
    await SystemTheme.accentColor.load();
  }

  await ThemeColorManager().initialize();

  final int? themeColor = await themeColorFuture;

  if (themeColor != null) {
    appTheme.updateThemeColor(Color(themeColor));
  }

  final String? locale = await localeFuture;

  appTheme.locale = localeFromString(locale);

  disableBrandingAnimation = (await disableBrandingAnimationFuture) ?? false;

  cafeMode = (await cafeModeFuture) == "true";

  // Load Linux custom window controls setting early for window configuration
  final bool linuxCustomWindowControls =
      (await linuxCustomWindowControlsFuture) ?? false;

  if (isDesktop && !Platform.isLinux) {
    try {
      await Window.initialize();
      if (Platform.isMacOS) {
        // Window.initialize() turns the full-size content view off, and bitsdojo_window turns it
        // back on when it shows the window. Turning it on before the first frame keeps the
        // content one size while the window first shows: a change there can make Flutter's macOS
        // compositor hand Impeller a surface of the old size, which crashes the raster thread.
        await WindowManipulator.enableFullSizeContentView();
      }
      await appTheme.setEffect();
    } catch (error) {
      warn$('Window effect initialization failed: $error');
      appTheme.windowEffect = WindowEffect.solid;
    }

    // Later theme changes must not depend on another frame being scheduled.
    appTheme.addListener(updateTheme);
  }

  WidgetsBinding.instance.platformDispatcher.onPlatformBrightnessChanged = () {
    WidgetsBinding.instance.handlePlatformBrightnessChanged();
    if (Platform.isMacOS || Platform.isWindows) {
      updateTheme();
    }

    if (Platform.isWindows) {
      $tray.updateTrayIcon();
    }
  };

  initialPath = await getInitialPath();
  libraryRegistry = LibraryRegistryProvider();
  await registerPlatformHosts();
  try {
    await libraryRegistry.ready;
    if (isDesktop && initialPath == null) {
      await libraryRegistry.migrateLegacyLocalHistory();
    }
  } on Object catch (error) {
    error$('Could not prepare the library registry: $error');
  }
  hasStartupLibrary = shouldOpenLibraryAtStartup(initialPath, libraryRegistry);
  await findSystemLocale();

  await $closeManager.initialize();

  if (isDesktop) {
    final icon = await TrayManager.getTrayIcon();
    await systemTray.initSystemTray(
      title: Platform.isMacOS ? null : 'Rune',
      iconPath: icon.path,
      isTemplate: true,
      isInstalled: icon.isInstalled,
    );

    final Menu menu = Menu();
    await menu.buildFrom([
      MenuItemLabel(label: 'Show', onClicked: (menuItem) => appWindow.show()),
    ]);
    await systemTray.setContextMenu(menu);

    TrayManager.registerEventHandlers();
  }

  final windowSizeMode = (await windowSizeModeFuture) ?? 'normal';
  final bool? rememberWindowSize = await rememberWindowSizeFuture;

  Size windowSize = windowSizes[windowSizeMode]!;

  if (rememberWindowSize == true) {
    final rememberedWindowSize = await getSavedWindowSize();

    if (rememberedWindowSize != null) {
      windowSize = rememberedWindowSize;
    }
  }

  if (isDesktop && !Platform.isLinux) {
    appWindow.size = windowSize;
  }

  // The assistant window shares these so it reads the same track and declares the
  // same cover-color capability, without a second provider's side effects.
  final playingItemCapabilities = PlayingItemCapabilitiesProvider();
  final playbackStatus = PlaybackStatusProvider(
    colorCapability: (item) => playingItemCapabilities.capabilityFor(
      item,
      (c) => c.getPrimaryColorByTrackIdRequest,
    ),
  );
  final screenSizeProvider = ScreenSizeProvider(appScale, !isDesktop);

  mainLoop(
    licenseProvider,
    linuxCustomWindowControls,
    appScale,
    screenSizeProvider: screenSizeProvider,
    peerSyncNotification: peerSyncNotification,
    playbackStatus: playbackStatus,
    playingItemCapabilities: playingItemCapabilities,
  );
  WidgetsBinding.instance.addPostFrameCallback((_) {
    unawaited(
      localNotifier.setup(
        appName: 'Rune',
        shortcutPolicy: ShortcutPolicy.requireCreate,
      ),
    );
    setAdaptiveSwitchingEnabled();
    setMixWithOthers();
    unawaited(applySavedAppleMusicVisuals());
    unawaited(setRoamingConfig());
    unawaited(setMixVisibilityConfig());
  });
  if (isDesktop && !Platform.isMacOS) {
    appWindow.show();
  }

  bool? storedFullScreen = await settingsManager.getValue<bool>(
    'fullscreen_state',
  );

  final mainWindowReady = Completer<void>();
  if (isDesktop) {
    doWhenWindowReady(() {
      if (Platform.isMacOS) {
        MacOSWindowControlButtonManager.shared.setVertical();
      }

      appWindow.size = windowSize;
      // Wayland forbids client-side window positioning; skip alignment there.
      if (!Platform.isLinux ||
          Platform.environment['WAYLAND_DISPLAY'] == null) {
        appWindow.alignment = Alignment.center;
      }
      appWindow.show();
      screenSizeProvider.enablePersistence();

      if (storedFullScreen != null && !isHeadlessLinux) {
        FullScreen.setFullScreen(storedFullScreen);
      }

      // Initialize Linux custom window controls with the current window state
      if (Platform.isLinux) {
        // The window is now ready, we can configure any Linux-specific settings here
        // Note: Actual frameless window configuration may require platform-specific integration
      }

      if (!mainWindowReady.isCompleted) {
        mainWindowReady.complete();
      }
    });
  } else {
    mainWindowReady.complete();
  }

  // The desktop assistant watches the music from its own transparent window beside
  // the main one. It opens after the main window so it never takes the focus.
  // The Assistant settings page drives the enable setting live from here,
  // where the main window's playback provider is in scope.
  if (isDesktop && !isHeadlessLinux) {
    Future<String?> wantedAssistant() async {
      final enabled = await settingsManager.getValue<bool>(
        kAssistantEnabledKey,
      );
      if (enabled != true) return null;
      return assistantCharacterNamed(
        await settingsManager.getValue<String>(kAssistantSkinKey),
      ).name;
    }

    final assistantSwitch = AssistantSwitch(
      wanted: wantedAssistant,
      open: (name, place) => openAssistantWindow(
        status: playbackStatus,
        characterName: name,
        place: place,
      ),
    );
    // Open after the main window has settled so the assistant child never
    // races the main window's first show for the focus.
    unawaited(mainWindowReady.future.then((_) => assistantSwitch.settle()));
    settingsManager.listenValue<bool>(
      kAssistantEnabledKey,
      (_) => assistantSwitch.changed(),
    );
    settingsManager.listenValue<String>(
      kAssistantSkinKey,
      (_) => assistantSwitch.changed(),
    );
  }
}

void mainLoop(
  LicenseProvider licenseProvider,
  bool linuxCustomWindowControls,
  AppScaleProvider appScale, {
  required ScreenSizeProvider screenSizeProvider,
  required PeerSyncNotification peerSyncNotification,
  required PlaybackStatusProvider playbackStatus,
  required PlayingItemCapabilitiesProvider playingItemCapabilities,
}) {
  final mainApp = MultiProvider(
    providers: [
      ChangeNotifierProvider.value(value: appScale),
      Provider(
        lazy: false,
        create: (_) => peerSyncNotification,
        dispose: (_, notification) => notification.dispose(),
      ),
      ChangeNotifierProvider(lazy: false, create: (_) => CrashProvider()),
      ChangeNotifierProvider(lazy: false, create: (_) => ScrobbleProvider()),
      ChangeNotifierProvider(lazy: false, create: (_) => PlaylistProvider()),
      ChangeNotifierProvider(
        lazy: false,
        create: (_) => RendererAttachmentProvider(),
      ),
      // After the renderer attachment: the system volume stands in only without a renderer.
      ChangeNotifierProvider(
        lazy: false,
        create: (context) => VolumeProvider(
          renderers: context.read<RendererAttachmentProvider>(),
        ),
      ),
      ChangeNotifierProvider(
        lazy: false,
        create: (_) => RequestCapabilitiesProvider(),
      ),
      ChangeNotifierProvider.value(value: playingItemCapabilities),
      ChangeNotifierProvider(lazy: false, create: (_) => ControllersProvider()),
      ChangeNotifierProvider.value(value: screenSizeProvider),
      ChangeNotifierProvider.value(value: playbackStatus),
      ChangeNotifierProvider.value(value: libraryRegistry),
      Provider(create: (_) => LocalFolderPickerProvider()),
      // The hub keeps the sign-ins made on this device in memory only, so
      // they are made again at every start, before the library open last is
      // opened again.
      Provider(
        lazy: false,
        create: (context) => DeviceSignIns(
          context.read<LibraryRegistryProvider>(),
          methods: platformSignInMethods,
        )..signInAtStartup(),
      ),
      ChangeNotifierProvider(
        lazy: false,
        create: (context) => LibraryOpenStateProvider(
          initialPath,
          context.read<LibraryRegistryProvider>(),
          beforeOpen: context.read<DeviceSignIns>().readyForStartup,
        ),
      ),
      ChangeNotifierProxyProvider<ScreenSizeProvider, ResponsiveProvider>(
        create: (context) =>
            ResponsiveProvider(context.read<ScreenSizeProvider>()),
        update: (context, screenSizeProvider, previous) =>
            previous ?? ResponsiveProvider(screenSizeProvider),
      ),
      ChangeNotifierProvider(create: (_) => $router),
      ChangeNotifierProvider(create: (_) => licenseProvider),
      ChangeNotifierProvider(create: (_) => BroadcastProvider()),
      ChangeNotifierProvider(create: (_) => FullScreenProvider()),
      ChangeNotifierProvider(create: (_) => VisualizerScenesProvider()),
      ChangeNotifierProvider(create: (_) => VisualizerTierProvider()),
      ChangeNotifierProxyProvider2<
        PlaybackStatusProvider,
        VisualizerScenesProvider,
        VisualizerLabProvider
      >(
        lazy: false,
        create: (_) => VisualizerLabProvider(),
        update: (_, status, scenes, previous) => previous!
          ..attachStatus(status)
          ..attachGpu(scenes.gpu),
      ),
      ChangeNotifierProvider(create: (_) => LibraryHomeProvider()),
      ChangeNotifierProxyProvider<
        LibraryOpenStateProvider,
        HistoryScopeProvider
      >(
        lazy: false,
        create: (context) => HistoryScopeProvider(
          initialLibraryRecordId: context
              .read<LibraryOpenStateProvider>()
              .openRecord
              ?.recordId,
          historyChanges: HistoryChanged.rustSignalStream.map(
            (signal) => signal.message.recordId,
          ),
        ),
        update: (_, libraryOpenState, previous) =>
            previous!
              ..syncLibraryRecordId(libraryOpenState.openRecord?.recordId),
      ),
      // Eager, so the peer metadata sync statuses are tracked from startup
      // and not only once a page reads the provider.
      ChangeNotifierProvider(
        lazy: false,
        create: (_) => LibraryManagerProvider(),
      ),
      ChangeNotifierProvider(create: (_) => PlaybackControllerProvider()),
      ChangeNotifierProvider(
        lazy: false,
        create: (_) => LinuxCustomWindowControlsProvider()
          ..initializeWithValue(linuxCustomWindowControls)
          ..initialize(),
      ),
    ],
    child: const Rune(),
  );
  runApp(mainApp);
}

final rootNavigatorKey = GlobalKey<NavigatorState>();

/// The notices of the running app, for the failures caught outside the widget
/// tree. [RuneLifecycle] owns them.
NoticeQueue? _notices;
MediaServerFailure? _pendingMediaServerStartupFailure;

/// Shows a failure nobody waits for. Failures that read the same are shown
/// once.
void _noticeRequestFailure(RequestFailure failure) {
  error$(
    'Request failed: request=${failure.request}, kind=${failure.kind}, '
    'cause=${failure.cause}, detail=${failure.detail}',
  );
  final context = rootNavigatorKey.currentContext;
  if (context == null) return;
  _notices?.add(
    requestFailureMessage(S.of(context), failure),
    (context) => showRequestFailureDialog(context, failure),
  );
}

/// Shows an asynchronous media server or broadcast startup failure once the
/// root overlay is available.
void _noticeMediaServerStartupFailure(MediaServerFailure failure) {
  final notices = _notices;
  final context = rootNavigatorKey.currentContext;
  if (notices == null || context == null || !context.mounted) {
    _pendingMediaServerStartupFailure = failure;
    return;
  }
  final s = S.of(context);
  final title = mediaServerFailureTitle(s, failure);
  final message = mediaServerFailureMessage(s, failure);
  notices.add(
    '$title: $message',
    (dialogContext) => showErrorDialog(
      context: dialogContext,
      title: title,
      errorMessage: message,
    ),
  );
}

Locale getLocaleFromPlatform() {
  final String localeName = Platform.localeName;

  final String normalized = localeName.split('.')[0];
  final List<String> parts = normalized.split('_');

  final String languageCode = parts[0];
  final String? countryCode = parts.length > 1 ? parts[1] : null;

  return Locale(languageCode, countryCode);
}

String? getWindowsFont(AppTheme theme) {
  if (!Platform.isWindows) return null;

  final locale = theme.locale ?? getLocaleFromPlatform();

  final lc = locale.languageCode.toLowerCase();
  final cc = locale.scriptCode?.toLowerCase();
  final rg = locale.countryCode?.toLowerCase();

  if (lc == 'ja') return "Yu Gothic";
  if (lc == 'ko') return "Malgun Gothic";
  if (lc == 'zh' && cc == 'hant') return "Microsoft JhengHei";
  if (lc == 'zh' && rg == 'tw') return "Microsoft JhengHei";
  if (lc == 'zh' && rg == 'hk') return "Microsoft JhengHei";
  if (lc == 'zh' && rg == 'mo') return "Microsoft JhengHei";
  if (lc == 'zh' && cc == 'hans') return "Microsoft YaHei";
  if (lc == 'zh' && rg == 'cn') return "Microsoft YaHei";
  if (lc == 'zh' && rg == 'sg') return "Microsoft YaHei";

  return null;
}

bool _linuxDefaultFontResolved = false;
String? _cachedLinuxDefaultFont;

String? getLinuxDefaultFont() {
  if (!Platform.isLinux) return null;
  if (_linuxDefaultFontResolved) return _cachedLinuxDefaultFont;
  _linuxDefaultFontResolved = true;

  _cachedLinuxDefaultFont = resolveLinuxDefaultFont();
  return _cachedLinuxDefaultFont;
}

String? resolvePlatformFont(AppTheme theme) {
  if (Platform.isWindows) return getWindowsFont(theme);
  if (Platform.isLinux) return getLinuxDefaultFont();
  return null;
}

class Rune extends StatefulWidget {
  const Rune({super.key});

  @override
  State<Rune> createState() => _RuneState();
}

class _RuneState extends State<Rune> {
  /// Hands the menus shown on the app's own navigator their routes.
  final _flyoutRoutes = FlyoutRouteObserver();

  /// Tracks open dialogs so the window stays draggable above their barrier.
  final _modalRoutes = ModalRouteObserver();

  // Resolve system locales separately since Flutter also calls the locale
  // callback for an explicit app locale.
  final _systemLocaleResolver = LocalizationsResolver(
    supportedLocales: AppLocalizations.supportedLocales,
    localeListResolutionCallback: resolveAppLocale,
  );

  @override
  void initState() {
    super.initState();
    _systemLocaleResolver.addListener(_onSystemLocaleChanged);
  }

  void _onSystemLocaleChanged() {
    if (appTheme.locale == null) setState(() {});
  }

  @override
  void dispose() {
    _systemLocaleResolver.dispose();
    _modalRoutes.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ChangeNotifierProvider.value(
      value: appTheme,
      builder: (context, child) {
        final appTheme = context.watch<AppTheme>();

        return FluentApp(
          title: appTitle,
          initialRoute: !hasStartupLibrary
              ? "/"
              : cafeMode
              ? '/cover_wall'
              : "/library",
          navigatorKey: rootNavigatorKey,
          navigatorObservers: [_flyoutRoutes, _modalRoutes],
          onGenerateRoute: (settings) {
            final routeName = settings.name!;

            if (routeName == '/' || routeName == '/scanning') {
              return NoEffectPageRoute<dynamic>(
                settings: settings,
                builder: (context) => WindowFrame(
                  DiscoveryFrame(routes[routeName]!(context)),
                  customRouteName: routeName,
                ),
              );
            }

            final page = RuneWithNavigationBarAndPlaybackControllor(
              routeName: routeName,
            );

            return NoEffectPageRoute<dynamic>(
              settings: settings,
              builder: (context) => WindowFrame(DiscoveryFrame(page)),
            );
          },
          debugShowCheckedModeBanner: false,
          color: appTheme.color,
          themeMode: appTheme.mode,
          theme: appTheme.themeData(
            Brightness.light,
            fontFamily: resolvePlatformFont(appTheme),
          ),
          darkTheme: appTheme.themeData(
            Brightness.dark,
            fontFamily: resolvePlatformFont(appTheme),
          ),
          locale:
              resolveAppLocaleOverride(
                appTheme.locale,
                AppLocalizations.supportedLocales,
              ) ??
              _systemLocaleResolver.locale,
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          builder: (context, child) {
            final theme = FluentTheme.of(context);

            final innerContent = Directionality(
              textDirection: appTheme.textDirection,
              child: Shortcuts(
                shortcuts: shortcuts,
                child: DismissKeyboardOnTap(
                  child: NavigationShortcutManager(
                    RuneLifecycle(
                      RevealEffectContext(
                        child: ModalWindowDragLayer(
                          hasOpenPopup: _modalRoutes.hasOpenPopup,
                          child: child!,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            );

            Widget content = ValueListenableBuilder<bool>(
              valueListenable: NativeSpectrumUnderlayController.instance.active,
              builder: (context, nativeUnderlayActive, inner) {
                final solidBg = appTheme.windowEffect == WindowEffect.solid;
                if (!solidBg) {
                  return ColoredBox(color: Colors.transparent, child: inner!);
                }
                if (!nativeUnderlayActive) {
                  return ColoredBox(
                    color: theme.micaBackgroundColor,
                    child: inner!,
                  );
                }
                final bottomPadding = MediaQuery.viewPaddingOf(context).bottom;
                final bleedDp = computeSpectrumTopBleedDp();
                return Stack(
                  fit: StackFit.expand,
                  children: [
                    Positioned(
                      left: 0,
                      right: 0,
                      top: 0,
                      bottom:
                          playbackControllerHeight + bottomPadding + bleedDp,
                      child: ColoredBox(color: theme.micaBackgroundColor),
                    ),
                    if (bottomPadding > 0)
                      Positioned(
                        left: 0,
                        right: 0,
                        bottom: 0,
                        height: bottomPadding,
                        child: ColoredBox(color: theme.micaBackgroundColor),
                      ),
                    inner!,
                  ],
                );
              },
              child: innerContent,
            );

            return StatusBarStyle(
              child: AppViewport(child: AppScaleShortcuts(child: content)),
            );
          },
        );
      },
    );
  }
}

class RuneLifecycle extends StatefulWidget {
  final Widget child;
  const RuneLifecycle(this.child, {super.key});

  @override
  RuneLifecycleState createState() => RuneLifecycleState();
}

class RuneLifecycleState extends State<RuneLifecycle>
    with WidgetsBindingObserver {
  late PlaybackStatusProvider status;
  late LicenseProvider license;
  PlaybackStatusProvider? _status;
  LicenseProvider? _license;
  bool _globalListenersAttached = false;
  Timer? _throttleTimer;
  bool _shouldCallUpdate = false;
  late final RemoteConnectionLossHandler _remoteLoss;
  late final RendererLinkLossHandler _rendererLinkLoss;
  late final LibraryShareSyncNotice _shareSyncNotice;
  late final RemoteLibraryReconnectNotice _remoteReconnect;
  late final HostedPlayerBridge _hostedPlayer;
  LibraryOpenStateProvider? _libraryState;
  LibraryManagerProvider? _libraryManager;
  String? _noticeOpenRecordId;
  StreamSubscription<RustSignalPack<RequestFailedResponse>>?
  _requestFailureSubscription;
  bool _subsonicReloginOpen = false;
  bool _reconnectingOpen = false;
  late final AutomaticDeviceSignIn _automaticSignIn;
  final _hostSubscriptions = <StreamSubscription<void>>[];
  bool _startupOpenChecked = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);

    _notices = NoticeQueue(
      () => mounted ? rootNavigatorKey.currentState?.overlay?.context : null,
    );
    final pendingMediaServerFailure = _pendingMediaServerStartupFailure;
    if (pendingMediaServerFailure != null) {
      _pendingMediaServerStartupFailure = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        _noticeMediaServerStartupFailure(pendingMediaServerFailure);
      });
    }
    final registry = context.read<LibraryRegistryProvider>();
    _automaticSignIn = AutomaticDeviceSignIn(
      signIns: context.read<DeviceSignIns>(),
      dialogContext: () =>
          mounted ? rootNavigatorKey.currentState?.overlay?.context : null,
      leaveLibrary: () async {
        if (!mounted) return;
        await closeLibrary(context);
        $$replace('/');
        // The library chooser is there once the current frame is out.
        await WidgetsBinding.instance.endOfFrame;
      },
      showLibrary: () => $$replace(cafeMode ? '/cover_wall' : '/library'),
    );
    _requestFailureSubscription = RequestFailedResponse.rustSignalStream.listen(
      (signal) {
        final failure = signal.message;
        if (failure.cause case RequestFailureCauseServiceSignInRequired(
          :final recordId,
        )) {
          // A library whose sign-in lives on this device signs in by itself.
          if (_automaticSignIn.needsSignIn(recordId)) return;
          if (_subsonicReloginOpen) return;
          final dialogContext = rootNavigatorKey.currentState?.overlay?.context;
          if (!signsInWithKeptCredential(registry.records, recordId) ||
              dialogContext == null ||
              !mounted ||
              !dialogContext.mounted) {
            return;
          }
          _subsonicReloginOpen = true;
          showSubsonicReloginDialog(
            dialogContext,
            registry,
            recordId,
          ).whenComplete(() => _subsonicReloginOpen = false);
          return;
        }
        if (failure.callId != null) {
          return;
        }
        _noticeRequestFailure(
          RequestFailure(
            failure.request,
            failure.kind,
            failure.detail,
            failure.cause,
          ),
        );
      },
    );

    _hostedPlayer = HostedPlayerBridge.attached();
    for (final MapEntry(key: family, value: host) in platformHosts.entries) {
      if (host is AuthorizingHost) {
        _hostSubscriptions.add(
          host.accessLost.listen((_) => _automaticSignIn.accessLost(family)),
        );
      }
      if (host is NetworkReportingHost) {
        _hostSubscriptions.add(
          host.networkBack.listen((_) => _automaticSignIn.networkBack()),
        );
      }
    }

    _remoteReconnect = RemoteLibraryReconnectNotice(
      reconnecting: RemoteLibraryReconnecting.rustSignalStream.map(
        (signal) => signal.message,
      ),
      reconnected: RemoteLibraryReconnected.rustSignalStream.map(
        (signal) => signal.message,
      ),
      losses: RemoteConnectionLost.rustSignalStream.map(
        (signal) => signal.message,
      ),
    );
    _remoteReconnect.addListener(_reconnectChanged);
    _remoteLoss = RemoteConnectionLossHandler(
      losses: RemoteConnectionLost.rustSignalStream.map(
        (signal) => signal.message,
      ),
      closeLibrary: () => closeLibrary(context),
      showLoss: (kind) {
        if (!mounted) return;
        final message = remoteLossMessage(S.of(context), kind);
        $$replace('/');
        WidgetsBinding.instance.addPostFrameCallback((_) {
          final rootContext = rootNavigatorKey.currentContext;
          if (rootContext != null) {
            showFailedToInitializeLibrary(rootContext, message);
          }
        });
      },
    );
    _shareSyncNotice = LibraryShareSyncNotice(
      updates: LibrarySyncStatusUpdated.rustSignalStream.map(
        (signal) => signal.message,
      ),
      showNotice: (failure) {
        if (!mounted) return;
        final s = S.of(context);
        final message = shareSyncFailureMessage(s, failure);
        _notices?.add(
          message,
          (context) => showErrorDialog(
            context: context,
            title: s.unknownError,
            errorMessage: message,
          ),
        );
      },
    );
    _rendererLinkLoss = RendererLinkLossHandler(
      losses: RendererLinkLost.rustSignalStream.map((signal) => signal.message),
      showNotice: (alias) {
        if (!mounted) return;
        final s = S.of(context);
        final message = s.rendererLinkLost(alias);
        _notices?.add(
          message,
          (context) => showInformationDialog(
            context: context,
            title: s.playOn,
            subtitle: message,
          ),
        );
      },
    );

    if (cafeMode && hasStartupLibrary) {
      unawaited(
        startCafePlaybackAfterOpen(
          libraryOpened: context.read<LibraryOpenStateProvider>().initialOpen,
          play: () async {
            // A library without analysis data cannot roam.
            if (!mounted || !canStartRoaming(context)) return;
            await operatePlaybackWithMixQuery(
              queries: const QueryList([
                ("lib::random", "1"),
                ("filter::analyzed", "true"),
                ("pipe::recommend", "-1"),
              ]),
              playbackMode: null,
              hintPosition: -1,
              initialPlaybackId: null,
              instantlyPlay: true,
              operateMode: PlaylistOperateMode.replace,
              fallbackPlayingItems: [],
            );
          },
        ),
      );
    }
  }

  Future<void> _recoverFailedStartupOpen(LibraryOpenStateProvider libraryPath) {
    final registry = libraryPath.registry;
    return recoverFailedStartupOpen(
      libraryOpened: libraryPath.initialOpen,
      failure: () => libraryPath.initialOpenFailure,
      libraryIsOpen: () => libraryPath.hasOpenLibrary,
      signInAgain: () async {
        await WidgetsBinding.instance.endOfFrame;
        final recordId = registry.lastOpenRecordId;
        final dialogContext = rootNavigatorKey.currentState?.overlay?.context;
        if (recordId == null ||
            dialogContext == null ||
            !dialogContext.mounted) {
          return false;
        }
        final updated = await showSubsonicReloginDialog(
          dialogContext,
          registry,
          recordId,
        );
        if (!updated) return false;
        await registry.open(recordId);
        return true;
      },
      showChooser: (failure) {
        if (!mounted) return;
        final s = S.of(context);
        final message = failure == null
            ? null
            : libraryFailureMessage(s, failure);
        final technicalDetails = failure == null
            ? null
            : libraryFailureDetails(s, failure);
        $$replace('/');
        WidgetsBinding.instance.addPostFrameCallback((_) {
          final rootContext = rootNavigatorKey.currentContext;
          if (rootContext == null) return;
          final recordId = registry.lastOpenRecordId;
          if (failure is DeviceSignInFailure && recordId != null) {
            // The sign-in needs the user, who can try it again from here.
            reopenAfterDeviceSignIn(
              rootContext,
              _automaticSignIn.signIns,
              recordId,
              failure,
              showLibrary: () =>
                  $$replace(cafeMode ? '/cover_wall' : '/library'),
            );
            return;
          }
          showFailedToInitializeLibrary(
            rootContext,
            message,
            technicalDetails: technicalDetails,
          );
        });
      },
    );
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();

    context.read<PeerSyncNotification?>()?.start(
      title: () => S.of(context).syncingRemoteLibrary,
    );
    final libraryPath = context.read<LibraryOpenStateProvider>();
    if (!_startupOpenChecked) {
      _startupOpenChecked = true;
      if (hasStartupLibrary) {
        unawaited(_recoverFailedStartupOpen(libraryPath));
      }
    }
    if (_libraryState != libraryPath) {
      _libraryState?.removeListener(_libraryChanged);
      _libraryState = libraryPath;
      _noticeOpenRecordId = libraryPath.registry.openRecordId;
      libraryPath.addListener(_libraryChanged);
    }

    final libraryManager = Provider.of<LibraryManagerProvider?>(
      context,
      listen: false,
    );
    if (_libraryManager != libraryManager) {
      _libraryManager?.removeListener(_updateSyncForeground);
      _libraryManager = libraryManager;
      libraryManager?.addListener(_updateSyncForeground);
      _updateSyncForeground();
    }

    final nextStatus = Provider.of<PlaybackStatusProvider>(
      context,
      listen: false,
    );
    if (!identical(_status, nextStatus)) {
      if (isDesktop) {
        _status?.removeListener(_throttleUpdateTray);
      }
      _status = nextStatus;
      status = nextStatus;
      if (isDesktop) {
        nextStatus.addListener(_throttleUpdateTray);
      }
    }

    final nextLicense = Provider.of<LicenseProvider>(context, listen: false);
    if (!identical(_license, nextLicense)) {
      _license?.removeListener(_updateLicense);
      _license = nextLicense;
      license = nextLicense;
      nextLicense.addListener(_updateLicense);
    }

    if (isDesktop && !_globalListenersAttached) {
      _globalListenersAttached = true;
      $router.addListener(_throttleUpdateTray);
      appTheme.addListener(_throttleUpdateTray);
    }
    if (isDesktop) {
      _throttleUpdateTray();
    }

    _updateLicense();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.detached) {
      unawaited(SettingsManager().flush());
    }
  }

  @override
  dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();

    _notices = null;
    _remoteLoss.dispose();
    _rendererLinkLoss.dispose();
    _shareSyncNotice.dispose();
    _hostedPlayer.dispose();
    _requestFailureSubscription?.cancel();
    for (final subscription in _hostSubscriptions) {
      subscription.cancel();
    }
    _libraryState?.removeListener(_libraryChanged);
    _libraryManager?.removeListener(_updateSyncForeground);
    _remoteReconnect.dispose();
    _license?.removeListener(_updateLicense);
    if (isDesktop) {
      _status?.removeListener(_throttleUpdateTray);
    }
    if (_globalListenersAttached) {
      _globalListenersAttached = false;
      $router.removeListener(_throttleUpdateTray);
      appTheme.removeListener(_throttleUpdateTray);
    }
    _throttleTimer?.cancel();
  }

  void _libraryChanged() {
    final recordId = _libraryState?.registry.openRecordId;
    if (recordId != _noticeOpenRecordId) {
      _noticeOpenRecordId = recordId;
      _remoteReconnect.clear();
    }
  }

  void _updateSyncForeground() {
    if (!mounted) return;
    final active = _libraryManager?.hasActiveInitializationWork ?? false;
    unawaited(updateAndroidSyncForeground(active));
  }

  void _reconnectChanged() {
    if (_remoteReconnect.value == null || _reconnectingOpen) return;
    final dialogContext = rootNavigatorKey.currentState?.overlay?.context;
    if (dialogContext == null || !dialogContext.mounted) return;
    _reconnectingOpen = true;
    showRemoteReconnectingDialog(
      dialogContext,
      _remoteReconnect,
    ).whenComplete(() => _reconnectingOpen = false);
  }

  void _throttleUpdateTray() {
    if (_throttleTimer?.isActive ?? false) {
      _shouldCallUpdate = true;
    } else {
      _updateTray();
      _throttleTimer = Timer(const Duration(milliseconds: 500), () {
        if (_shouldCallUpdate) {
          _updateTray();
          _shouldCallUpdate = false;
        }
      });
    }
  }

  void _updateTray() {
    if (isDesktop) {
      $tray.updateTray(context);
    }
  }

  void _updateLicense() {
    if (isDesktop) {
      if (!license.isPro) {
        final evaluationMode = S.of(context).evaluationMode;
        appWindow.title = 'Rune [$evaluationMode]';
      } else {
        appWindow.title = 'Rune';
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return widget.child;
  }
}
