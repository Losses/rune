import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/library_manager.dart';
import 'package:rune/providers/library_open_state.dart';
import 'package:rune/providers/library_registry.dart';
import 'package:rune/screens/settings_library/widgets/progress_button.dart';
import 'package:rune/utils/api/request_failure.dart';
import 'package:rune/utils/dialogs/no_analysis/not_analyzed_text.dart';
import 'package:rune/widgets/library_task_button.dart';

class _FakeLibraryManager extends ChangeNotifier
    implements LibraryManagerProvider {
  ScanTaskProgress? scanProgress;
  AnalyzeTaskProgress? analyzeProgress;
  DeduplicateTaskProgress? deduplicateProgress;

  @override
  ScanTaskProgress? getScanTaskProgress(String? recordId) => scanProgress;

  @override
  AnalyzeTaskProgress? getAnalyzeTaskProgress(String? recordId) =>
      analyzeProgress;

  @override
  DeduplicateTaskProgress? getDeduplicateTaskProgress(String? recordId) =>
      deduplicateProgress;

  void tick() => notifyListeners();

  @override
  Stream<RequestFailure> get failureFeedback => const Stream.empty();

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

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
    recordId: 'test-library',
    alias: 'Music',
    kind: LibraryRecordKindSummaryLocal(libraryId: 'library', path: '/music'),
  );

  testWidgets(
    'LibraryTaskButton and NotAnalyzedText skip rebuilds on unchanged progress ticks and keep parity',
    (tester) async {
      final (openState, registry) = await _openState(record);
      final manager = _FakeLibraryManager();
      addTearDown(openState.dispose);
      addTearDown(registry.dispose);
      addTearDown(manager.dispose);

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
            home: Column(
              children: [
                ScanLibraryButton(title: 'Scan'),
                AnalyzeLibraryButton(title: 'Analyze'),
                DeduplicateLibraryButton(title: 'Deduplicate'),
                NotAnalyzedText(collection: false),
              ],
            ),
          ),
        ),
      );
      await tester.pump();

      final rebuildCounts = <Type, int>{};
      final previousCallback = debugOnRebuildDirtyWidget;
      debugOnRebuildDirtyWidget = (element, builtOnce) {
        final type = element.widget.runtimeType;
        rebuildCounts[type] = (rebuildCounts[type] ?? 0) + 1;
        previousCallback?.call(element, builtOnce);
      };
      addTearDown(() => debugOnRebuildDirtyWidget = previousCallback);

      // 1. Start scanning (status transition: idle -> working).
      manager.scanProgress = ScanTaskProgress(
        recordId: record.recordId,
        progress: 0,
        total: 100,
        phase: ScanTaskPhase.indexFiles,
        status: TaskStatus.working,
      );
      manager.tick();
      await tester.pump();

      expect(find.byType(ProgressButton), findsOneWidget);
      final scanningButton = tester.widget<ProgressButton>(
        find.byType(ProgressButton),
      );
      expect(scanningButton.progress, 0.0);
      expect(find.textContaining('scanning'), findsOneWidget);

      // 2. Fire 100 scan progress ticks (fraction changes 1..100 / 100).
      rebuildCounts.clear();
      for (var i = 1; i <= 100; i++) {
        manager.scanProgress = ScanTaskProgress(
          recordId: record.recordId,
          progress: i,
          total: 100,
          phase: ScanTaskPhase.indexFiles,
          status: TaskStatus.working,
        );
        manager.tick();
        await tester.pump();
      }

      // Only ScanLibraryButton and its child LibraryTaskButton should rebuild
      // for scan fraction updates (100, not 300 across all 3 buttons).
      expect(rebuildCounts[ScanLibraryButton], 100);
      expect(rebuildCounts[AnalyzeLibraryButton] ?? 0, 0);
      expect(rebuildCounts[DeduplicateLibraryButton] ?? 0, 0);
      expect(rebuildCounts[LibraryTaskButton], 100);
      expect(rebuildCounts[NotAnalyzedText] ?? 0, 0);
      expect(
        tester.widget<ProgressButton>(find.byType(ProgressButton)).progress,
        1.0,
      );

      // 3. Fire 50 unrelated notifications (e.g. peer sync / Apple Music sync ticks).
      rebuildCounts.clear();
      for (var i = 0; i < 50; i++) {
        manager.tick();
        await tester.pump();
      }
      expect(rebuildCounts[ScanLibraryButton] ?? 0, 0);
      expect(rebuildCounts[AnalyzeLibraryButton] ?? 0, 0);
      expect(rebuildCounts[DeduplicateLibraryButton] ?? 0, 0);
      expect(rebuildCounts[LibraryTaskButton] ?? 0, 0);
      expect(rebuildCounts[NotAnalyzedText] ?? 0, 0);

      // 4. Transition to analyzing (scan finished, analyze working).
      manager.scanProgress = ScanTaskProgress(
        recordId: record.recordId,
        progress: 100,
        total: 100,
        phase: ScanTaskPhase.indexFiles,
        status: TaskStatus.finished,
      );
      manager.analyzeProgress = AnalyzeTaskProgress(
        recordId: record.recordId,
        progress: 0,
        total: 50,
        status: TaskStatus.working,
      );
      manager.tick();
      await tester.pump();

      expect(find.byType(ProgressButton), findsOneWidget);
      expect(find.textContaining('analyzing'), findsOneWidget);

      // 5. Fire 50 analyze progress ticks.
      rebuildCounts.clear();
      for (var i = 1; i <= 50; i++) {
        manager.analyzeProgress = AnalyzeTaskProgress(
          recordId: record.recordId,
          progress: i,
          total: 50,
          status: TaskStatus.working,
        );
        manager.tick();
        await tester.pump();
      }
      expect(rebuildCounts[AnalyzeLibraryButton], 50);
      expect(rebuildCounts[ScanLibraryButton] ?? 0, 0);
      expect(rebuildCounts[DeduplicateLibraryButton] ?? 0, 0);
      expect(rebuildCounts[LibraryTaskButton], 50);
      expect(rebuildCounts[NotAnalyzedText] ?? 0, 0);
      expect(
        tester.widget<ProgressButton>(find.byType(ProgressButton)).progress,
        1.0,
      );
    },
  );
}
