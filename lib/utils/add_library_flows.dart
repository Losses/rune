import 'package:fluent_ui/fluent_ui.dart';
import 'package:provider/provider.dart';

import '../bindings/bindings.dart';
import '../providers/library_manager.dart';
import '../providers/library_registry.dart';
import '../providers/local_folder_picker.dart';
import 'android_media_permission.dart';
import 'api/add_trusted_server.dart';
import 'api/register_device_on_server.dart';
import 'api/request_failure.dart';
import 'dialogs/failed_to_initialize_library.dart';
import 'dialogs/information/error.dart';
import 'dialogs/information/information.dart';
import '../screens/settings_neighbors/utils/show_search_remote_device_dialog.dart';
import 'l10n.dart';
import 'router/navigation.dart';
import 'rune_log.dart';

Future<void> addLocalFolderLibrary(
  BuildContext context, {
  bool navigateIfFailed = false,
  Future<String?> Function(BuildContext context)? pickDirectory,
}) async {
  final registry = Provider.of<LibraryRegistryProvider>(context, listen: false);
  final libraryManager = Provider.of<LibraryManagerProvider>(
    context,
    listen: false,
  );

  if (!await requestAndroidPermission()) return;
  if (!context.mounted) return;
  final path =
      await (pickDirectory ??
          Provider.of<LocalFolderPickerProvider>(
            context,
            listen: false,
          ).pickDirectory)(context);
  info$("Path selected $path");
  if (path == null || !context.mounted) return;

  final alias = path.split('/').where((part) => part.isNotEmpty).last;
  try {
    final record = await registerAndOpenLocalFolder(
      context,
      registry,
      path,
      alias,
    );
    if (record == null) return;
    libraryManager.scanLibrary(record.recordId, isInitializeTask: true);
  } catch (error) {
    if (!context.mounted) return;
    final s = S.of(context);
    await showFailedToInitializeLibrary(
      context,
      libraryFailureMessage(s, error),
      technicalDetails: libraryFailureDetails(s, error),
    );
    if (navigateIfFailed) $$replace('/');
  }
}

Future<void> pairRuneDevice(
  BuildContext context, {
  Future<(DiscoveredDeviceMessage, bool?)?> Function(BuildContext)? showSearch,
  Future<void> Function(String, List<String>)? trustDevice,
  Future<void> Function(List<String>, String)? registerDevice,
}) async {
  final s = S.of(context);
  final register = registerDevice ?? registerDeviceOnServer;
  var preQuizRegistered = false;
  final response =
      await (showSearch ??
          (ctx) => showSearchRemoteDeviceDialog(
            ctx,
            registerDevice: (hosts, fingerprint) async {
              await register(hosts, fingerprint);
              preQuizRegistered = true;
            },
          ))(context);
  if (response == null) return;
  final (device, correct) = response;
  if (correct == null) return;

  if (!correct) {
    if (!context.mounted) return;
    showInformationDialog(
      context: context,
      title: s.pairingFailureTitle,
      subtitle: s.pairingFailureMessage,
    );
    return;
  }

  try {
    await (trustDevice ?? addTrustedServer)(device.fingerprint, device.addresses);
  } catch (error) {
    if (!context.mounted) return;
    showErrorDialog(
      context: context,
      title: s.unknownError,
      errorMessage: requestErrorText(S.of(context), error),
    );
    return;
  }

  if (!preQuizRegistered) {
    try {
      await register(device.addresses, device.fingerprint);
    } catch (error) {
      if (!context.mounted) return;
      showErrorDialog(
        context: context,
        title: s.unknownError,
        errorMessage: requestErrorText(S.of(context), error),
      );
      return;
    }
  }
}

/// Whether Rune may read a local folder library on this device, asking for
/// the Android permissions it needs when it does not.
Future<bool> requestAndroidPermission() => requestAndroidLibraryPermissions();
