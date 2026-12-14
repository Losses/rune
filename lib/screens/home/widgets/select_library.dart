import 'package:flutter_svg/svg.dart';
import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../../utils/apple_music_sign_in.dart';
import '../../../utils/l10n.dart';
import '../../../utils/router/navigation.dart';
import '../../../utils/library_ui/library_ui_state.dart';
import '../../../bindings/bindings.dart';
import '../../../utils/dialogs/failed_to_initialize_library.dart';
import '../../../utils/library_sign_in.dart';
import '../../../widgets/settings/settings_button.dart';
import '../../../providers/library_registry.dart';
import '../../../providers/responsive_providers.dart';

import '../../settings_library/widgets/add_library_setting_button.dart';

class SelectLibraryPage extends StatefulWidget {
  const SelectLibraryPage({super.key});

  @override
  State<SelectLibraryPage> createState() => _SelectLibraryPageState();
}

class _SelectLibraryPageState extends State<SelectLibraryPage> {
  /// Whether a library is being opened. Every open that finishes replaces the
  /// root route, which restarts the startup animation, so a tap on a library
  /// while one is opening must not start another. The tiles are disabled to
  /// show it; the flag is also checked first in the handler because a second
  /// tap can arrive before the rebuild that disables them.
  bool _opening = false;

  @override
  Widget build(BuildContext context) {
    final theme = FluentTheme.of(context);

    final r = Provider.of<ResponsiveProvider>(context);

    final registry = Provider.of<LibraryRegistryProvider>(context);
    final records = registry.records
        .where(
          (record) => switch (record.kind) {
            LibraryRecordKindSummaryLocal() ||
            LibraryRecordKindSummaryReplica() ||
            LibraryRecordKindSummarySubsonic() ||
            LibraryRecordKindSummaryOpenDal() ||
            LibraryRecordKindSummaryAppleMusic() ||
            LibraryRecordKindSummaryRunePeerService() => true,
            _ => false,
          },
        )
        .toList();

    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 400, maxHeight: 560),
        child: Container(
          padding: const EdgeInsets.all(8),
          child: Column(
            children: [
              if (!r.smallerOrEqualTo(DeviceType.belt, false))
                SvgPicture.asset(
                  'assets/mono_color_logo.svg',
                  colorFilter: ColorFilter.mode(
                    theme.inactiveColor,
                    BlendMode.srcIn,
                  ),
                ),
              DeviceTypeBuilder(
                deviceType: const [
                  DeviceType.band,
                  DeviceType.belt,
                  DeviceType.car,
                  DeviceType.station,
                ],
                builder: (context, activeBreakpoint) {
                  switch (activeBreakpoint) {
                    case DeviceType.station:
                      return const SizedBox(height: 20);
                    case DeviceType.car:
                      return const SizedBox(height: 14);
                    case DeviceType.belt:
                      return const SizedBox(height: 2);
                    case DeviceType.band:
                      return const SizedBox(height: 0);
                    default:
                      return const SizedBox(height: 20);
                  }
                },
              ),
              Expanded(
                child: SingleChildScrollView(
                  child: SizedBox(
                    width: double.maxFinite,
                    child: ListView.builder(
                      // The list is in the middle of the window, not at its
                      // edges.
                      padding: EdgeInsets.zero,
                      shrinkWrap: true,
                      itemCount: records.length + 1,
                      itemBuilder: (context, index) {
                        if (index == 0) {
                          // Adding a library while one opens would race the
                          // pending route replacement.
                          return AddLibrarySettingButton(
                            tryClose: false,
                            navigateIfFailed: false,
                            enabled: !_opening,
                          );
                        }

                        final record = records[index - 1];
                        final itemPath = switch (record.kind) {
                          LibraryRecordKindSummaryLocal(:final path) => path,
                          _ => '',
                        };
                        final fileName = switch (record.kind) {
                          LibraryRecordKindSummaryReplica() ||
                          LibraryRecordKindSummarySubsonic() ||
                          LibraryRecordKindSummaryOpenDal() ||
                          LibraryRecordKindSummaryAppleMusic() ||
                          LibraryRecordKindSummaryRunePeerService() =>
                            record.alias,
                          _ => localFolderName(itemPath),
                        };

                        return SettingsButton(
                          icon: switch (record.kind) {
                            LibraryRecordKindSummarySubsonic() ||
                            LibraryRecordKindSummaryAppleMusic() ||
                            LibraryRecordKindSummaryRunePeerService() =>
                              Symbols.music_note,
                            LibraryRecordKindSummaryOpenDal() => Symbols.cloud,
                            _ => Symbols.folder,
                          },
                          title: fileName,
                          subtitle: switch (record.kind) {
                            LibraryRecordKindSummarySubsonic(:final endpoint) ||
                            LibraryRecordKindSummaryOpenDal(
                              :final endpoint,
                            ) => endpoint,
                            LibraryRecordKindSummaryAppleMusic() =>
                              appleMusicSubtitleText(S.of(context)),
                            LibraryRecordKindSummaryRunePeerService(
                              :final ownerAlias,
                            ) =>
                              ownerAlias ?? S.of(context).runeDevice,
                            _ => describeLibraryPath(S.of(context), itemPath),
                          },
                          onPressed: _opening
                              ? null
                              : () async {
                                  if (_opening) return;
                                  setState(() => _opening = true);
                                  try {
                                    // A sign-in the user was told about and
                                    // closed leaves them here.
                                    if (!await openLibraryWithSignIn(
                                      context,
                                      registry,
                                      record.recordId,
                                    )) {
                                      return;
                                    }
                                    $$replace('/library');
                                  } catch (error) {
                                    if (!context.mounted) return;
                                    final s = S.of(context);
                                    await showFailedToInitializeLibrary(
                                      context,
                                      libraryFailureMessage(s, error),
                                      technicalDetails: libraryFailureDetails(
                                        s,
                                        error,
                                      ),
                                    );
                                  } finally {
                                    if (mounted) {
                                      setState(() => _opening = false);
                                    }
                                  }
                                },
                        );
                      },
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
