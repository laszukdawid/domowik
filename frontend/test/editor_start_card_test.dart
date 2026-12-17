import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/editor_start_card.dart';
import 'package:domowik_editor/planner_theme.dart';

Widget _wrap(Widget child) {
  return MaterialApp(
    theme: buildPlannerTheme(),
    home: Scaffold(body: child),
  );
}

void main() {
  group('PlannerTheme', () {
    test('buildPlannerTheme configures warm architectural tokens', () {
      final theme = buildPlannerTheme();
      expect(theme.useMaterial3, isTrue);
      expect(theme.scaffoldBackgroundColor, PlannerColors.canvas);
      expect(theme.colorScheme.primary, PlannerColors.primary);
      expect(theme.colorScheme.surface, PlannerColors.surface);
      expect(theme.colorScheme.onSurface, PlannerColors.ink);
      expect(theme.colorScheme.onSurfaceVariant, PlannerColors.inkSecondary);
      expect(theme.colorScheme.outlineVariant, PlannerColors.hairline);
      expect(theme.colorScheme.error, PlannerColors.danger);
    });
  });

  group('EditorStartCard', () {
    testWidgets(
      'signed-in hosted mode highlights photo scan and ready rooms pill',
      (tester) async {
        var scanTapped = 0;
        var readyTapped = 0;
        var drawTapped = 0;
        var openTapped = 0;
        var dismissTapped = 0;

        await tester.pumpWidget(
          _wrap(
            EditorStartCard(
              canScanFromPhotos: true,
              requiresSignInToScan: false,
              readyRoomCount: 2,
              onScanFromPhotos: () => scanTapped++,
              onOpenReadyRooms: () => readyTapped++,
              onDrawManually: () => drawTapped++,
              onOpenPlan: () => openTapped++,
              onDismiss: () => dismissTapped++,
            ),
          ),
        );

        expect(find.text("Let's build your home"), findsOneWidget);
        expect(
          find.text(
            'Take photos of a room to create an editable 3D floor plan.',
          ),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('start-card-scan-room')),
          findsOneWidget,
        );
        expect(find.text('Scan a room from photos'), findsOneWidget);
        expect(
          find.byKey(const ValueKey('start-card-sign-in-hint')),
          findsNothing,
        );
        expect(
          find.byKey(const ValueKey('start-card-ready-rooms')),
          findsOneWidget,
        );
        expect(find.text('2 scanned rooms ready to place'), findsOneWidget);

        await tester.tap(find.byKey(const ValueKey('start-card-scan-room')));
        await tester.tap(find.byKey(const ValueKey('start-card-ready-rooms')));
        await tester.tap(
          find.byKey(const ValueKey('start-card-draw-manually')),
        );
        await tester.tap(find.byKey(const ValueKey('start-card-open-plan')));
        await tester.tap(find.byKey(const ValueKey('start-card-dismiss')));
        await tester.pump();

        expect(scanTapped, 1);
        expect(readyTapped, 1);
        expect(drawTapped, 1);
        expect(openTapped, 1);
        expect(dismissTapped, 1);
      },
    );

    testWidgets('singular ready room label and custom scan label', (
      tester,
    ) async {
      await tester.pumpWidget(
        _wrap(
          EditorStartCard(
            canScanFromPhotos: true,
            requiresSignInToScan: false,
            readyRoomCount: 1,
            scanLabel: 'Scan room from photos',
            onScanFromPhotos: () {},
            onOpenReadyRooms: () {},
            onDrawManually: () {},
          ),
        ),
      );

      expect(find.text('Scan room from photos'), findsOneWidget);
      expect(find.text('1 scanned room ready to place'), findsOneWidget);
    });

    testWidgets(
      'signed-out hosted mode keeps scan CTA prominent with sign-in hint',
      (tester) async {
        var scanTapped = 0;

        await tester.pumpWidget(
          _wrap(
            EditorStartCard(
              canScanFromPhotos: true,
              requiresSignInToScan: true,
              readyRoomCount: 0,
              onScanFromPhotos: () => scanTapped++,
              onDrawManually: () {},
              onOpenPlan: () {},
            ),
          ),
        );

        final scanButton = find.byKey(const ValueKey('start-card-scan-room'));
        expect(scanButton, findsOneWidget);
        expect(
          find.byKey(const ValueKey('start-card-sign-in-hint')),
          findsOneWidget,
        );
        expect(find.text('Sign in to scan'), findsOneWidget);
        expect(
          find.byKey(const ValueKey('start-card-ready-rooms')),
          findsNothing,
        );

        await tester.tap(scanButton);
        await tester.pump();
        expect(scanTapped, 1);
      },
    );

    testWidgets(
      'standalone mode promotes Draw manually to primary and hides Scan CTA',
      (tester) async {
        var drawTapped = 0;
        var openTapped = 0;
        var importTapped = 0;

        await tester.pumpWidget(
          _wrap(
            EditorStartCard(
              canScanFromPhotos: false,
              requiresSignInToScan: false,
              onDrawManually: () => drawTapped++,
              onOpenPlan: () => openTapped++,
              onImportRoomFile: () => importTapped++,
            ),
          ),
        );

        expect(
          find.text('Draw walls, add doors and furniture, or import a room.'),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('start-card-scan-room')),
          findsNothing,
        );
        expect(
          find.byKey(const ValueKey('start-card-sign-in-hint')),
          findsNothing,
        );

        final drawFinder = find.byKey(
          const ValueKey('start-card-draw-manually'),
        );
        expect(drawFinder, findsOneWidget);
        expect(tester.widget(drawFinder), isA<FilledButton>());

        await tester.tap(drawFinder);
        await tester.tap(find.byKey(const ValueKey('start-card-open-plan')));
        await tester.tap(find.byKey(const ValueKey('start-card-import-room')));
        await tester.pump();

        expect(drawTapped, 1);
        expect(openTapped, 1);
        expect(importTapped, 1);
      },
    );

    testWidgets(
      'renders cleanly on narrow mobile viewport with zero overflow',
      (tester) async {
        tester.view.physicalSize = const Size(375, 667);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        await tester.pumpWidget(
          _wrap(
            EditorStartCard(
              canScanFromPhotos: true,
              requiresSignInToScan: true,
              readyRoomCount: 3,
              onScanFromPhotos: () {},
              onOpenReadyRooms: () {},
              onDrawManually: () {},
              onOpenPlan: () {},
              onDismiss: () {},
            ),
          ),
        );
        await tester.pumpAndSettle();

        expect(tester.takeException(), isNull);
        expect(
          find.byKey(const ValueKey('start-card-scan-room')),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('start-card-ready-rooms')),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('start-card-draw-manually')),
          findsOneWidget,
        );
      },
    );

    testWidgets('scrolls gracefully on very short mobile viewport', (
      tester,
    ) async {
      tester.view.physicalSize = const Size(360, 420);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);

      await tester.pumpWidget(
        _wrap(
          EditorStartCard(
            canScanFromPhotos: true,
            requiresSignInToScan: true,
            readyRoomCount: 2,
            onScanFromPhotos: () {},
            onOpenReadyRooms: () {},
            onDrawManually: () {},
            onOpenPlan: () {},
            onDismiss: () {},
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(tester.takeException(), isNull);
    });
  });
}
