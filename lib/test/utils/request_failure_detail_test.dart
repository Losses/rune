import 'package:fluent_ui/fluent_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../bindings/bindings.dart';
import '../../l10n/app_localizations.dart';
import '../../l10n/app_localizations_en.dart';
import '../../providers/library_registry.dart';
import '../../utils/api/request_failure.dart';
import '../../utils/dialogs/failed_to_initialize_library.dart';
import '../../utils/library_registry_messages.dart';

void main() {
  final s = AppLocalizationsEn();

  test('maps distinct library failure kinds to actionable messages', () {
    expect(
      libraryRegistryFailureMessage(
        s,
        RegisterLibraryFailureKind.nodeNotInitialized,
      ),
      s.libraryNodeNotInitialized,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        OpenLibraryFailureKind.nodeNotInitialized,
      ),
      s.libraryNodeNotInitialized,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        RegisterLibraryFailureKind.permissionDenied,
      ),
      s.libraryPermissionDenied,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        OpenLibraryFailureKind.permissionDenied,
      ),
      s.libraryPermissionDenied,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        RegisterLibraryFailureKind.orphanedRedirect,
      ),
      s.libraryOrphanedRedirect,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        RegisterLibraryFailureKind.databaseMigrationFailed,
      ),
      s.libraryDatabaseMigrationFailed,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        OpenLibraryFailureKind.databaseMigrationFailed,
      ),
      s.libraryDatabaseMigrationFailed,
    );
    expect(
      libraryRegistryFailureMessage(
        s,
        RegisterLibraryFailureKind.documentFolderUnavailable,
      ),
      s.documentFolderUnavailable,
    );
  });

  test('separates concise summary from raw diagnostic detail', () {
    const detail = 'Android SAF error: create directory: SecurityException';
    const failure = RequestFailure(
      'RegisterLocalLibraryRequest',
      RequestErrorKind.internal,
      detail,
      RequestFailureCauseLibraryRegistrationFailed(
        kind: RegisterLibraryFailureKind.permissionDenied,
      ),
    );

    expect(requestFailureSummary(s, failure), s.libraryPermissionDenied);
    expect(requestFailureDetail(failure), detail);
    expect(requestFailureMessage(s, failure), s.libraryPermissionDenied);
    expect(libraryFailureMessage(s, failure), s.libraryPermissionDenied);
    expect(libraryFailureDetails(s, failure), detail);
  });

  testWidgets('showRequestFailureDialog shows expandable technical details', (
    tester,
  ) async {
    const detail = 'Redirected catalog at /tmp/.0.db has no recorded authority';
    const failure = RequestFailure(
      'RegisterLocalLibraryRequest',
      RequestErrorKind.internal,
      detail,
      RequestFailureCauseLibraryRegistrationFailed(
        kind: RegisterLibraryFailureKind.orphanedRedirect,
      ),
    );

    await tester.pumpWidget(
      FluentApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        locale: const Locale('en'),
        home: Builder(
          builder: (context) => Button(
            onPressed: () => showRequestFailureDialog(context, failure),
            child: const Text('Trigger'),
          ),
        ),
      ),
    );

    await tester.tap(find.text('Trigger'));
    await tester.pumpAndSettle();

    expect(find.text(s.libraryOrphanedRedirect), findsOneWidget);
    expect(find.text(s.technicalDetails), findsOneWidget);

    await tester.tap(find.text(s.technicalDetails));
    await tester.pumpAndSettle();

    expect(find.text(detail), findsOneWidget);
  });

  testWidgets(
    'showFailedToInitializeLibrary keeps summary in body and raw detail in Expander',
    (tester) async {
      const detail = 'Android SAF error: create directory: SecurityException';
      const failure = RequestFailure(
        'RegisterLocalLibraryRequest',
        RequestErrorKind.internal,
        detail,
        RequestFailureCauseLibraryRegistrationFailed(
          kind: RegisterLibraryFailureKind.permissionDenied,
        ),
      );

      await tester.pumpWidget(
        FluentApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          locale: const Locale('en'),
          home: Builder(
            builder: (context) => Button(
              onPressed: () => showFailedToInitializeLibrary(
                context,
                libraryFailureMessage(s, failure),
                technicalDetails: libraryFailureDetails(s, failure),
              ),
              child: const Text('Trigger'),
            ),
          ),
        ),
      );

      await tester.tap(find.text('Trigger'));
      await tester.pumpAndSettle();

      expect(find.text(s.libraryPermissionDenied), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(Expander),
          matching: find.text(s.libraryPermissionDenied),
        ),
        findsNothing,
      );
      expect(find.text(s.technicalDetails), findsOneWidget);
      expect(find.text(detail).hitTestable(), findsNothing);

      await tester.tap(find.text(s.technicalDetails));
      await tester.pumpAndSettle();

      expect(
        find.descendant(
          of: find.byType(Expander),
          matching: find.text(detail),
        ),
        findsOneWidget,
      );
      expect(find.text(detail).hitTestable(), findsOneWidget);
    },
  );
}
