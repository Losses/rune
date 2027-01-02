import 'dart:async';

import 'package:animated_flip_counter/animated_flip_counter.dart';
import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mesh_gradient/mesh_gradient.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/providers/library_open_state.dart';
import 'package:rune/providers/library_registry.dart';
import 'package:rune/screens/welcome/scanning.dart';

Future<(LibraryOpenStateProvider, LibraryRegistryProvider)> _openState(
  LibraryRecordSummary record,
) async {
  final registry = LibraryRegistryProvider(
    loadRecords: () async => ListLibraryRecordsResponse(
      records: [record],
      invalidRecords: const [],
      open: OpenRecord(
        recordId: record.recordId,
        generation: Uint64.fromBigInt(BigInt.one),
      ),
      lastOpenRecord: null,
    ),
  );
  final state = LibraryOpenStateProvider(null, registry);
  await state.initialOpen;
  return (state, registry);
}

void main() {
  const record = LibraryRecordSummary(
    shareSync: false,
    recordId: 'scan-record',
    alias: 'Music',
    kind: LibraryRecordKindSummaryLocal(libraryId: 'library', path: '/music'),
  );

  testWidgets(
    'ScanningPage isolates 10 consecutive progress updates to the counter subtree',
    (tester) async {
      final (openState, registry) = await _openState(record);
      final states = StreamController<LibraryTaskStateChanged>.broadcast(
        sync: true,
      );
      final manager = LibraryManagerProvider(libraryTaskStates: states.stream);
      addTearDown(openState.dispose);
      addTearDown(registry.dispose);
      addTearDown(manager.dispose);
      addTearDown(states.close);

      states.add(
        const LibraryTaskStateChanged(
          state: LibraryTaskStateScanRunning(
            recordId: 'scan-record',
            runId: 'run-1',
            progress: 0,
            total: 100,
            phase: ScanTaskPhase.indexFiles,
          ),
        ),
      );

      await tester.pumpWidget(
        MultiProvider(
          providers: [
            ChangeNotifierProvider<LibraryOpenStateProvider>.value(
              value: openState,
            ),
            ChangeNotifierProvider<LibraryManagerProvider>.value(
              value: manager,
            ),
          ],
          child: const FluentApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: ScanningPage(),
          ),
        ),
      );
      await tester.pump();
      final initialGradient = tester.widget<AnimatedMeshGradient>(
        find.byType(AnimatedMeshGradient),
      );

      final rebuildCounts = <Type, int>{};
      final previousCallback = debugOnRebuildDirtyWidget;
      debugOnRebuildDirtyWidget = (element, builtOnce) {
        final type = element.widget.runtimeType;
        rebuildCounts[type] = (rebuildCounts[type] ?? 0) + 1;
        previousCallback?.call(element, builtOnce);
      };
      addTearDown(() => debugOnRebuildDirtyWidget = previousCallback);

      for (var i = 1; i <= 10; i++) {
        states.add(
          LibraryTaskStateChanged(
            state: LibraryTaskStateScanRunning(
              recordId: 'scan-record',
              runId: 'run-1',
              progress: i,
              total: 100,
              phase: ScanTaskPhase.indexFiles,
            ),
          ),
        );
        await tester.pump();
      }

      // AnimatedMeshGradient calls setState internally on its own animation
      // loop, so verify the widget instance itself is never recreated while
      // ScanningPage and its static layout ancestors have 0 rebuilds.
      final afterGradient = tester.widget<AnimatedMeshGradient>(
        find.byType(AnimatedMeshGradient),
      );
      expect(rebuildCounts[ScanningPage] ?? 0, 0);
      expect(identical(initialGradient, afterGradient), isTrue);
      expect(rebuildCounts[SafeArea] ?? 0, 0);
      expect(rebuildCounts[AnimatedFlipCounter], 10);
      expect(
        tester
            .widget<AnimatedFlipCounter>(find.byType(AnimatedFlipCounter))
            .value,
        10,
      );

      // Flush the zero-duration timer scheduled by AnimatedMeshGradient.initState.
      await tester.pumpWidget(const SizedBox());
      await tester.pump(Duration.zero);
    },
  );
}
