import 'dart:math';

import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:material_symbols_icons/material_symbols_icons.dart';

import '../../utils/l10n.dart';
import '../../utils/gpu_info.dart';
import '../../utils/settings_manager.dart';
import '../../utils/api/system_info.dart';
import '../../utils/router/navigation.dart';
import '../../utils/router/router_aware_flyout_controller.dart';
import '../../utils/dialogs/register/show_register_dialog.dart';
import '../../widgets/context_menu_wrapper.dart';
import '../../widgets/no_shortcuts.dart';
import '../../widgets/settings/settings_group.dart';
import '../../widgets/settings/settings_scroll_view.dart';
import '../../widgets/tile/fancy_cover.dart';
import '../../widgets/navigation_bar/page_content_frame.dart';
import '../../bindings/bindings.dart';
import '../../providers/license.dart';

import '../settings_home/settings_home.dart';
import '../../widgets/playback_controller/static_menu_flyout.dart';

const size = 400.0;

/// The first eight characters of [sha], or all of it when it is shorter: a
/// build without git information has an empty one.
String shortBuildHash(String sha) => sha.substring(0, min(8, sha.length));

/// The About page's hidden dialog, opened from the logo's context menu.
Future<void> showMysteriousDialog(BuildContext context) {
  return $showModal<void>(
    context,
    (context, $close) => NoShortcuts(
      ContentDialog(
        title: Text(S.of(context).mysteriousModalTitle),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              S.of(context).mysteriousModalContent,
              style: TextStyle(height: 1.4),
            ),
          ],
        ),
        actions: [
          Button(
            onPressed: () {
              $close(null);
            },
            child: Text(S.of(context).close),
          ),
        ],
      ),
    ),
    barrierDismissible: true,
    dismissWithEsc: true,
  );
}

class SettingsAboutPage extends StatefulWidget {
  const SettingsAboutPage({super.key});

  @override
  State<SettingsAboutPage> createState() => _SettingsAboutPageState();
}

class _SettingsAboutPageState extends State<SettingsAboutPage> {
  late final Future<SystemInfoResponse> _systemInfoFuture = systemInfo();
  late final Future<GpuPerformanceInfo?> _gpuPerformanceFuture =
      GpuInfo.getPerformance();

  @override
  Widget build(BuildContext context) {
    return PageContentFrame(
      builder: (context) => FutureBuilder<SystemInfoResponse>(
        future: _systemInfoFuture,
        builder: (context, systemSnapshot) {
          return FutureBuilder<GpuPerformanceInfo?>(
            future: _gpuPerformanceFuture,
            builder: (context, gpuSnapshot) {
              final s = S.of(context);
              return SettingsScrollView(
                leading: const _LogoSection(),
                children: [
                  SettingsGroup(
                    title: s.player,
                    children: [
                      _BuildInfo(data: systemSnapshot.data),
                      const _ActivationInfo(),
                      const _CopyrightInfo(),
                    ],
                  ),
                  SettingsGroup(
                    title: s.system,
                    children: [
                      SystemInfo(
                        data: systemSnapshot.data,
                        gpuPerformance: gpuSnapshot.data,
                        showTitle: false,
                      ),
                    ],
                  ),
                ],
              );
            },
          );
        },
      ),
    );
  }
}

class _LogoSection extends StatefulWidget {
  const _LogoSection();

  @override
  State<_LogoSection> createState() => _LogoSectionState();
}

class _LogoSectionState extends State<_LogoSection> {
  final _contextController = RouterAwareFlyoutController();
  final _contextAttachKey = GlobalKey();

  @override
  Widget build(BuildContext context) {
    final isHorizontal = SettingsLayoutScope.maybeOf(context)?.isHorizontal ?? false;

    return Padding(
      padding: isHorizontal
          ? const EdgeInsets.fromLTRB(48, 0, 24, 0)
          : const EdgeInsets.fromLTRB(12, 0, 12, 24),
      child: Column(
        crossAxisAlignment:
            isHorizontal ? CrossAxisAlignment.center : CrossAxisAlignment.start,
        mainAxisSize: MainAxisSize.min,
        children: [
          ContextMenuWrapper(
            contextAttachKey: _contextAttachKey,
            contextController: _contextController,
            onContextMenu: (offset) async {
              final triggeredMysterious = await SettingsManager()
                  .getValue<bool>(SettingsHomePage.mysteriousKey);

              if (triggeredMysterious == true) return;
              if (!context.mounted) return;

              final targetContext = _contextAttachKey.currentContext;

              if (targetContext == null) return;
              final box = targetContext.findRenderObject() as RenderBox;

              if (!mounted) return;
              final position = box.localToGlobal(
                offset,
                ancestor: Navigator.of(context).context.findRenderObject(),
              );

              _contextController.showFlyout(
                position: position,
                builder: (context) {
                  return StaticMenuFlyout(
                    items: [
                      MenuFlyoutItem(
                        leading: const Icon(Symbols.controller_gen),
                        text: Text(S.of(context).mysteriousButton),
                        onPressed: () {
                          SettingsManager().setValue(
                            SettingsHomePage.mysteriousKey,
                            true,
                          );

                          showMysteriousDialog(context);
                        },
                      ),
                    ],
                  );
                },
              );
            },
            onMiddleClick: (_) {},
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 220),
              child: const Device(),
            ),
          ),
          const SizedBox(height: 24),
          SvgPicture.asset(
            'assets/mono_color_logo.svg',
            width: 128,
            colorFilter: ColorFilter.mode(
              FluentTheme.of(context).inactiveColor,
              BlendMode.srcIn,
            ),
          ),
          if (!isHorizontal) const SizedBox(height: 4),
        ],
      ),
    );
  }
}

class SystemInfo extends StatelessWidget {
  const SystemInfo({
    super.key,
    required this.data,
    this.gpuName,
    this.gpuPerformance,
    this.showTitle = true,
  });

  final SystemInfoResponse? data;
  final String? gpuName;
  final GpuPerformanceInfo? gpuPerformance;
  final bool showTitle;

  @override
  Widget build(BuildContext context) {
    final s = S.of(context);
    final score = gpuPerformance?.score;
    final tier = gpuPerformance?.tier;
    return _InfoTable(
      title: showTitle ? s.system : null,
      rows: [
        [s.operatingSystem, data?.systemName ?? ""],
        [s.systemVersion, data?.systemOsVersion ?? ""],
        [s.kernelVersion, data?.systemKernelVersion ?? ""],
        [s.hostName, data?.systemHostName ?? ""],
        [s.gpu, gpuPerformance?.rendererName ?? gpuName ?? ""],
        [s.gpuScore, score != null ? '$score FPS' : ""],
        [s.gpuTier, tier != null ? s.gpuTierValue(tier) : ""],
      ],
    );
  }
}

class _BuildInfo extends StatelessWidget {
  const _BuildInfo({required this.data});

  final SystemInfoResponse? data;

  @override
  Widget build(BuildContext context) {
    return _InfoTable(
      rows: [
        [S.of(context).buildHash, shortBuildHash(data?.buildSha ?? "")],
        [S.of(context).buildDate, data?.buildDate ?? ""],
        [
          S.of(context).commitDate,
          data?.buildCommitTimestamp.split("T")[0] ?? "",
        ],
        [S.of(context).rustcVersion, data?.buildRustcSemver ?? ""],
      ],
    );
  }
}

class _InfoTable extends StatelessWidget {
  final String? title;
  final List<List<String>> rows;

  const _InfoTable({this.title, required this.rows});

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (title case final tableTitle?) ...[
          Text(tableTitle, style: FluentTheme.of(context).typography.subtitle),
          const SizedBox(height: 4),
        ],
        Table(
          columnWidths: const {
            0: IntrinsicColumnWidth(),
            1: IntrinsicColumnWidth(),
            2: FixedColumnWidth(12),
            3: FlexColumnWidth(),
          },
          defaultVerticalAlignment: TableCellVerticalAlignment.middle,
          children: rows
              .map(
                (row) => TableRow(
                  children: [
                    const SizedBox(height: 20),
                    Text(row[0]),
                    const SizedBox(),
                    Text(row[1]),
                  ],
                ),
              )
              .toList(),
        ),
      ],
    );
  }
}

class _ActivationInfo extends StatelessWidget {
  const _ActivationInfo();

  @override
  Widget build(BuildContext context) {
    final license = Provider.of<LicenseProvider>(context);
    final theme = FluentTheme.of(context);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          S.of(context).activation,
          style: theme.typography.subtitle,
        ),
        const SizedBox(height: 4),
        Text(
          license.isPro
              ? S.of(context).runeIsActivated
              : S.of(context).evaluationMode,
        ),
        const SizedBox(height: 4),
        license.isPro
            ? Text(S.of(context).youMayBeAVictimOfGenuineSoftware)
            : HyperlinkButton(
                style: ButtonStyle(
                  padding: WidgetStateProperty.all(EdgeInsets.zero),
                  backgroundColor: WidgetStateProperty.all(Colors.transparent),
                  textStyle: WidgetStateProperty.resolveWith((states) {
                    if (states.isHovered) {
                      return TextStyle(
                        fontWeight: FontWeight.w600,
                        color: theme.resources.textOnAccentFillColorPrimary,
                      );
                    }
                    return TextStyle(
                      fontWeight: FontWeight.w600,
                      color: theme.resources.textOnAccentFillColorSecondary,
                    );
                  }),
                ),
                child: Text(S.of(context).considerPurchase),
                onPressed: () => showRegisterDialog(context),
              ),
      ],
    );
  }
}

class _CopyrightInfo extends StatelessWidget {
  const _CopyrightInfo();

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          S.of(context).copyright,
          style: FluentTheme.of(context).typography.subtitle,
        ),
        const SizedBox(height: 4),
        Text(S.of(context).copyrightAnnouncement),
        const SizedBox(height: 4),
        Text(S.of(context).licenseAnnouncement),
      ],
    );
  }
}

class Device extends StatefulWidget {
  const Device({super.key});

  @override
  State<Device> createState() => _DeviceState();
}

class _DeviceState extends State<Device> {
  int configIndex = 0;
  int colorHash = 0;
  Random random = Random();

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    return Listener(
      onPointerUp: (_) {
        setState(() {
          configIndex = random.nextInt(9);
          colorHash = random.nextInt(100);
        });
      },
      child: FocusableActionDetector(
        child: AspectRatio(
          aspectRatio: (5360 / 2814),
          child: Stack(
            alignment: Alignment.center,
            children: [
              SvgPicture.asset(
                'assets/device-layer-1.svg',
                width: size,
                colorFilter: ColorFilter.mode(
                  theme.accentColor.normal,
                  BlendMode.srcIn,
                ),
              ),
              SvgPicture.asset(
                'assets/device-layer-2.svg',
                width: size,
              ),
              LayoutBuilder(builder: (context, constraints) {
                return FancyCover(
                  size: constraints.maxWidth * 0.41,
                  ratio: 9 / 16,
                  texts: (
                    S.of(context).runePlayer,
                    S.of(context).axiomDesign,
                    "Version 0.0.5-dev",
                  ),
                  colorHash: colorHash,
                  configIndex: configIndex,
                );
              }),
              SvgPicture.asset(
                'assets/device-layer-3.svg',
                width: size,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
