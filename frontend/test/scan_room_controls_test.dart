import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/planner_theme.dart';
import 'package:domowik_editor/scan_room_controls.dart';

Widget _wrap(Widget child) {
  return MaterialApp(
    theme: buildPlannerTheme(),
    home: Scaffold(body: Center(child: child)),
  );
}

void main() {
  group('ScanRoomHeaderControls', () {
    testWidgets(
      'keeps Scan room consistent and shows separate ready pill when rooms exist',
      (tester) async {
        var scanTapped = 0;
        var readyTapped = 0;

        await tester.pumpWidget(
          _wrap(
            ScanRoomHeaderControls(
              canScanFromPhotos: true,
              readyRoomCount: 0,
              onScanFromPhotos: () => scanTapped++,
              onOpenReadyRooms: () => readyTapped++,
            ),
          ),
        );

        expect(find.byKey(const ValueKey('tool-scan-room')), findsOneWidget);
        expect(find.text('Scan room'), findsOneWidget);
        expect(find.byKey(const ValueKey('tool-ready-rooms')), findsNothing);
        expect(find.byKey(const ValueKey('tool-import-room')), findsNothing);

        await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
        await tester.pump();
        expect(scanTapped, 1);

        // Now with 2 ready rooms: Scan room still scans, and "2 ready" opens sheet.
        await tester.pumpWidget(
          _wrap(
            ScanRoomHeaderControls(
              canScanFromPhotos: true,
              readyRoomCount: 2,
              onScanFromPhotos: () => scanTapped++,
              onOpenReadyRooms: () => readyTapped++,
            ),
          ),
        );

        expect(find.byKey(const ValueKey('tool-scan-room')), findsOneWidget);
        expect(find.byKey(const ValueKey('tool-ready-rooms')), findsOneWidget);
        expect(find.text('2 ready'), findsOneWidget);

        await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
        await tester.tap(find.byKey(const ValueKey('tool-ready-rooms')));
        await tester.pump();

        expect(scanTapped, 2);
        expect(readyTapped, 1);
      },
    );

    testWidgets('compact mode keeps icon-only Scan room and tooltip', (
      tester,
    ) async {
      var scanTapped = 0;

      await tester.pumpWidget(
        _wrap(
          ScanRoomHeaderControls(
            canScanFromPhotos: true,
            compact: true,
            onScanFromPhotos: () => scanTapped++,
          ),
        ),
      );

      expect(find.byKey(const ValueKey('tool-scan-room')), findsOneWidget);
      expect(find.text('Scan room'), findsNothing);
      expect(find.byIcon(Icons.photo_camera_outlined), findsOneWidget);
      expect(find.byTooltip('Scan a room from photos'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pump();
      expect(scanTapped, 1);
    });

    testWidgets('overflow menu provides local room file import in scan mode', (
      tester,
    ) async {
      var importTapped = 0;

      await tester.pumpWidget(
        _wrap(
          ScanRoomHeaderControls(
            canScanFromPhotos: true,
            onScanFromPhotos: () {},
            onImportLocalFile: () => importTapped++,
          ),
        ),
      );

      expect(find.byKey(const ValueKey('tool-scan-room-more')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('tool-scan-room-more')));
      await tester.pumpAndSettle();

      await tester.tap(find.text('Import room file (.domo-room.json)'));
      await tester.pumpAndSettle();
      expect(importTapped, 1);
    });

    testWidgets('standalone mode falls back to Import room button', (
      tester,
    ) async {
      var importTapped = 0;

      await tester.pumpWidget(
        _wrap(
          ScanRoomHeaderControls(
            canScanFromPhotos: false,
            onImportLocalFile: () => importTapped++,
          ),
        ),
      );

      expect(find.byKey(const ValueKey('tool-import-room')), findsOneWidget);
      expect(find.text('Import room'), findsOneWidget);
      expect(find.byKey(const ValueKey('tool-scan-room')), findsNothing);

      await tester.tap(find.byKey(const ValueKey('tool-import-room')));
      await tester.pump();
      expect(importTapped, 1);
    });
  });

  group('ScannedRoomsDialog', () {
    testWidgets('renders ready rooms, actions, and quiet local import link', (
      tester,
    ) async {
      ScannedRoomItem? placed;
      ScannedRoomItem? deleted;
      var scannedNew = 0;
      var refreshed = 0;
      var importedLocal = 0;

      final rooms = [
        const ScannedRoomItem(
          id: 'room-1',
          name: 'Living Room',
          clearAreaM2: 16.34,
          openingCount: 2,
          itemCount: 3,
        ),
        const ScannedRoomItem(
          id: 'room-2',
          name: 'Study',
          clearAreaM2: 9.5,
          openingCount: 1,
        ),
      ];

      await tester.pumpWidget(
        _wrap(
          ScannedRoomsDialog(
            rooms: rooms,
            onScanNewRoom: () => scannedNew++,
            onRefresh: () => refreshed++,
            onPlaceRoom: (room) => placed = room,
            onDeleteRoom: (room) => deleted = room,
            onImportLocalFile: () => importedLocal++,
          ),
        ),
      );

      expect(find.byKey(const ValueKey('room-drafts-dialog')), findsOneWidget);
      expect(find.text('Scanned rooms'), findsOneWidget);
      expect(find.text('Scan a new room'), findsOneWidget);
      expect(find.text('Living Room'), findsOneWidget);
      expect(find.text('16.3 m² · 2 openings · 3 items'), findsOneWidget);
      expect(find.text('Study'), findsOneWidget);
      expect(find.text('9.5 m² · 1 opening'), findsOneWidget);
      expect(find.text('Import room file (.domo-room.json)'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('room-draft-open-source')));
      await tester.tap(find.byKey(const ValueKey('room-drafts-refresh')));
      await tester.tap(find.byKey(const ValueKey('room-draft-place-room-1')));
      await tester.tap(find.byKey(const ValueKey('room-draft-delete-room-2')));
      await tester.tap(find.byKey(const ValueKey('room-import-local-file')));
      await tester.pump();

      expect(scannedNew, 1);
      expect(refreshed, 1);
      expect(placed?.id, 'room-1');
      expect(deleted?.id, 'room-2');
      expect(importedLocal, 1);
    });

    testWidgets('renders friendly empty state when no scanned rooms exist', (
      tester,
    ) async {
      await tester.pumpWidget(
        _wrap(
          ScannedRoomsDialog(
            rooms: const [],
            onScanNewRoom: () {},
            onPlaceRoom: (_) {},
          ),
        ),
      );

      expect(
        find.text(
          'No scanned rooms waiting yet. Take photos of a room and it will appear right here ready to place.',
        ),
        findsOneWidget,
      );
    });

    testWidgets(
      'disables actions while a room is busy and shows error inline',
      (tester) async {
        var placedCount = 0;

        await tester.pumpWidget(
          _wrap(
            ScannedRoomsDialog(
              rooms: const [
                ScannedRoomItem(
                  id: 'room-1',
                  name: 'Kitchen',
                  clearAreaM2: 12.0,
                  openingCount: 1,
                ),
              ],
              busyRoomId: 'room-1',
              error: 'Could not reach server',
              onScanNewRoom: () {},
              onPlaceRoom: (_) => placedCount++,
              onDeleteRoom: (_) {},
            ),
          ),
        );

        expect(find.text('Could not reach server'), findsOneWidget);
        await tester.tap(find.byKey(const ValueKey('room-draft-place-room-1')));
        await tester.pump();
        expect(placedCount, 0);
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
            ScannedRoomsDialog(
              rooms: const [
                ScannedRoomItem(
                  id: 'room-1',
                  name: 'Very Long Primary Bedroom Name That Should Ellipsize',
                  clearAreaM2: 21.4,
                  openingCount: 3,
                  itemCount: 5,
                ),
              ],
              onScanNewRoom: () {},
              onRefresh: () {},
              onPlaceRoom: (_) {},
              onDeleteRoom: (_) {},
              onImportLocalFile: () {},
            ),
          ),
        );
        await tester.pumpAndSettle();

        expect(tester.takeException(), isNull);
      },
    );
  });
}
