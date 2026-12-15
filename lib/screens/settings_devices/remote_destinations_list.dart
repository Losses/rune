import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:material_symbols_icons/symbols.dart';

import '../../utils/l10n.dart';
import '../../utils/router/navigation.dart';
import '../../utils/dialogs/failed_to_initialize_library.dart';
import '../../utils/dialogs/subsonic/subsonic_relogin_dialog.dart';
import '../../providers/library_registry.dart';
import '../../bindings/bindings.dart';

import '../settings_neighbors/widgets/settings_tile_title.dart';

List<Widget> buildRemoteDestinationItems(
  BuildContext context, {
  required String selectedItem,
  required ValueChanged<String> onSelect,
}) {
  final s = S.of(context);
  final registry = Provider.of<LibraryRegistryProvider>(context);
  final allRecords = registry.records
      .where(
        (record) => switch (record.kind) {
          LibraryRecordKindSummaryReplica() ||
          LibraryRecordKindSummaryRemoteControl() => true,
          _ => false,
        },
      )
      .toList();

  return [
    for (final item in allRecords)
      _buildRemoteDestinationTile(
        context: context,
        s: s,
        registry: registry,
        item: item,
        isSelectedLibrary: item.recordId == selectedItem,
        onSelect: () => onSelect(item.recordId),
      ),
  ];
}

Widget _buildRemoteDestinationTile({
  required BuildContext context,
  required dynamic s,
  required LibraryRegistryProvider registry,
  required LibraryRecordSummary item,
  required bool isSelectedLibrary,
  required VoidCallback onSelect,
}) {
  final path = switch (item.kind) {
    LibraryRecordKindSummaryReplica() => item.alias,
    LibraryRecordKindSummaryRemoteControl(:final endpoint) => endpoint ?? '',
    _ => '',
  };
  final isCurrentLibrary = item.recordId == registry.openRecordId;

  return ListTile.selectable(
    title: SettingsTileTitle(
      icon: Symbols.devices,
      title: item.alias,
      subtitle: path,
      showActions: isSelectedLibrary,
      actionsBuilder: (context) => Wrap(
        spacing: 12,
        runSpacing: 8,
        children: [
          Button(
            onPressed: () async {
              try {
                await openLibraryWithSubsonicRelogin(
                  context,
                  registry,
                  item.recordId,
                );
              } catch (error) {
                if (!context.mounted) return;
                await showFailedToInitializeLibrary(
                  context,
                  libraryFailureMessage(s, error),
                  technicalDetails: libraryFailureDetails(s, error),
                );
                return;
              }

              if (!context.mounted) return;
              $push('/library');
            },
            child: Text(s.switchTo),
          ),
          Button(
            onPressed: isCurrentLibrary
                ? null
                : () async {
                    try {
                      await registry.remove(item.recordId);
                    } catch (error) {
                      if (!context.mounted) return;
                      await showFailedToInitializeLibrary(
                        context,
                        libraryFailureMessage(s, error),
                        technicalDetails: libraryFailureDetails(s, error),
                      );
                    }
                  },
            child: Text(s.removeLibrary),
          ),
        ],
      ),
    ),
    selected: isSelectedLibrary,
    onSelectionChange: (_) => onSelect(),
  );
}

class RemoteDestinationsList extends StatefulWidget {
  const RemoteDestinationsList({super.key});

  @override
  State<RemoteDestinationsList> createState() => _RemoteDestinationsListState();
}

class _RemoteDestinationsListState extends State<RemoteDestinationsList> {
  String selectedItem = '';

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: buildRemoteDestinationItems(
        context,
        selectedItem: selectedItem,
        onSelect: (id) => setState(() => selectedItem = id),
      ),
    );
  }
}
