import 'dart:async';

import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';
import 'package:rune/bindings/bindings.dart';
import 'package:rune/l10n/app_localizations.dart';
import 'package:rune/providers/responsive_providers.dart';
import 'package:rune/screens/settings_laboratory/widgets/settings/database_maintenance_settings.dart';
import 'package:rune/utils/api/compact_library_database.dart';
import 'package:rune/utils/api/request_failure.dart';

final _strings = lookupAppLocalizations(const Locale('en'));

class _Responsive extends ChangeNotifier implements ResponsiveProvider {
  @override
  DeviceType getActiveDeviceType(List<DeviceType> deviceTypes) => DeviceType.tv;

  @override
  bool smallerOrEqualTo(DeviceType type, [bool autoOrientation = true]) =>
      false;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Future<void> _pumpCard(
  WidgetTester tester,
  DatabaseMaintenanceRunner run,
) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = const Size(1280, 800);
  addTearDown(tester.view.reset);
  final responsive = _Responsive();
  addTearDown(responsive.dispose);
  await tester.pumpWidget(
    ChangeNotifierProvider<ResponsiveProvider>.value(
      value: responsive,
      child: FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: ScaffoldPage(content: DatabaseMaintenanceSettings(run: run)),
      ),
    ),
  );
  await tester.pump();
}

void main() {
  testWidgets('runs maintenance, shows progress, then the result dialog', (
    tester,
  ) async {
    final pending = Completer<DatabaseMaintenanceResult>();
    var calls = 0;
    await _pumpCard(tester, () {
      calls++;
      return pending.future;
    });

    expect(find.text(_strings.databaseMaintenance), findsOneWidget);
    expect(find.text(_strings.databaseMaintenanceRun), findsOneWidget);

    await tester.tap(find.text(_strings.databaseMaintenanceRun));
    await tester.pump();

    // While the pass runs the button gives way to a progress indicator.
    expect(calls, 1);
    expect(find.byType(ProgressRing), findsOneWidget);
    expect(find.text(_strings.databaseMaintenanceRunning), findsOneWidget);
    expect(find.text(_strings.databaseMaintenanceRun), findsNothing);

    pending.complete(
      const DatabaseMaintenanceResult(
        coversNormalized: 3,
        provenanceSlimmed: 7,
        bytesBefore: 2 * 1024 * 1024,
        bytesAfter: 1024 * 1024,
        vacuumed: true,
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text(_strings.databaseMaintenance), findsWidgets);
    expect(find.textContaining('Covers optimized: 3'), findsOneWidget);
    expect(find.textContaining('Metadata rows slimmed: 7'), findsOneWidget);
    expect(
      find.textContaining('Database size: 2.0 MiB to 1.0 MiB'),
      findsOneWidget,
    );
    expect(
      find.textContaining(_strings.databaseMaintenanceVacuumed),
      findsOneWidget,
    );

    await tester.tap(find.text(_strings.close));
    await tester.pumpAndSettle();

    // The card is ready to run again.
    expect(find.text(_strings.databaseMaintenanceRun), findsOneWidget);
    expect(find.byType(ProgressRing), findsNothing);
  });

  testWidgets('reports a skipped VACUUM in the result', (tester) async {
    await _pumpCard(
      tester,
      () async => const DatabaseMaintenanceResult(
        coversNormalized: 0,
        provenanceSlimmed: 0,
        bytesBefore: 512,
        bytesAfter: 512,
        vacuumed: false,
      ),
    );

    await tester.tap(find.text(_strings.databaseMaintenanceRun));
    await tester.pumpAndSettle();

    expect(find.textContaining('Covers optimized: 0'), findsOneWidget);
    expect(find.textContaining('Database size: 512 B to 512 B'), findsOneWidget);
    expect(
      find.textContaining(_strings.databaseMaintenanceVacuumSkipped),
      findsOneWidget,
    );

    await tester.tap(find.text(_strings.close));
    await tester.pumpAndSettle();
  });

  testWidgets('shows a request failure in an error dialog and recovers', (
    tester,
  ) async {
    await _pumpCard(tester, () async {
      throw const RequestFailure(
        'CompactLibraryDatabaseRequest',
        RequestErrorKind.unavailable,
        'no library is open on this device',
      );
    });

    await tester.tap(find.text(_strings.databaseMaintenanceRun));
    await tester.pumpAndSettle();

    expect(
      find.text(
        '${_strings.requestUnavailable}: no library is open on this device',
      ),
      findsOneWidget,
    );
    expect(find.byType(FilledButton), findsOneWidget);

    await tester.tap(find.text(_strings.close));
    await tester.pumpAndSettle();

    expect(find.text(_strings.databaseMaintenanceRun), findsOneWidget);
    expect(find.byType(ProgressRing), findsNothing);
  });
}
