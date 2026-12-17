import 'package:flutter/material.dart';

import 'planner_theme.dart';

/// Inline empty-canvas start card floated over a new, empty floor plan.
///
/// Renders without a modal backdrop so the canvas stays visible underneath.
/// Adapts between photo-capture-capable environments and standalone local use.
class EditorStartCard extends StatelessWidget {
  const EditorStartCard({
    super.key,
    required this.canScanFromPhotos,
    required this.requiresSignInToScan,
    this.readyRoomCount = 0,
    this.scanLabel,
    this.onScanFromPhotos,
    this.onOpenReadyRooms,
    required this.onDrawManually,
    this.onOpenPlan,
    this.onImportRoomFile,
    this.onDismiss,
  });

  /// Whether the environment supports creating a room by scanning photos.
  final bool canScanFromPhotos;

  /// Whether scanning photos requires signing in first.
  final bool requiresSignInToScan;

  /// Number of scanned rooms currently waiting to be placed on the plan.
  final int readyRoomCount;

  /// Optional custom label for the photo-scan primary button.
  final String? scanLabel;

  /// Called when the user chooses to scan a room from photos.
  final VoidCallback? onScanFromPhotos;

  /// Called when the user opens the list of ready scanned rooms.
  final VoidCallback? onOpenReadyRooms;

  /// Called when the user chooses to start drawing walls manually.
  final VoidCallback onDrawManually;

  /// Called when the user chooses to open an existing plan.
  final VoidCallback? onOpenPlan;

  /// Called when a standalone user chooses to import a local room file.
  final VoidCallback? onImportRoomFile;

  /// Called when the user dismisses the card to reveal the empty canvas.
  final VoidCallback? onDismiss;

  String get _effectiveScanLabel {
    final trimmed = scanLabel?.trim();
    if (trimmed != null && trimmed.isNotEmpty) return trimmed;
    return 'Scan a room from photos';
  }

  @override
  Widget build(BuildContext context) {
    final showReadyShortcut = readyRoomCount > 0 && onOpenReadyRooms != null;
    final subtitle = canScanFromPhotos
        ? 'Take photos of a room to create an editable 3D floor plan.'
        : 'Draw walls, add doors and furniture, or import a room.';

    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 16),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 440),
          child: Container(
            key: const ValueKey('editor-start-card'),
            decoration: BoxDecoration(
              color: PlannerColors.surface,
              borderRadius: BorderRadius.circular(PlannerColors.sheetRadius),
              border: Border.all(color: PlannerColors.hairline),
              boxShadow: [
                BoxShadow(
                  color: PlannerColors.ink.withValues(alpha: 0.08),
                  blurRadius: 32,
                  offset: const Offset(0, 12),
                ),
                BoxShadow(
                  color: PlannerColors.ink.withValues(alpha: 0.03),
                  blurRadius: 6,
                  offset: const Offset(0, 2),
                ),
              ],
            ),
            child: Material(
              type: MaterialType.transparency,
              borderRadius: BorderRadius.circular(PlannerColors.sheetRadius),
              clipBehavior: Clip.antiAlias,
              child: Stack(
                children: [
                  Padding(
                    padding: const EdgeInsets.fromLTRB(28, 28, 28, 24),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Center(
                          child: _IsometricRoomIllustration(
                            showScanAccent: canScanFromPhotos,
                          ),
                        ),
                        const SizedBox(height: 16),
                        const Text(
                          "Let's build your home",
                          textAlign: TextAlign.center,
                          style: TextStyle(
                            fontSize: 24,
                            fontWeight: FontWeight.w700,
                            color: PlannerColors.ink,
                            letterSpacing: -0.4,
                            height: 1.2,
                          ),
                        ),
                        const SizedBox(height: 8),
                        Text(
                          subtitle,
                          textAlign: TextAlign.center,
                          style: const TextStyle(
                            fontSize: 14,
                            fontWeight: FontWeight.w400,
                            color: PlannerColors.inkSecondary,
                            height: 1.45,
                          ),
                        ),
                        const SizedBox(height: 22),
                        if (canScanFromPhotos) ...[
                          _buildPrimaryScanButton(),
                          if (requiresSignInToScan) ...[
                            const SizedBox(height: 7),
                            const Text(
                              'Sign in to scan',
                              key: ValueKey('start-card-sign-in-hint'),
                              textAlign: TextAlign.center,
                              style: TextStyle(
                                fontSize: 12,
                                fontWeight: FontWeight.w500,
                                color: PlannerColors.inkSecondary,
                              ),
                            ),
                          ],
                          if (showReadyShortcut) ...[
                            const SizedBox(height: 10),
                            _buildReadyRoomsPill(),
                          ],
                          const SizedBox(height: 14),
                          _buildHostedSecondaryRow(),
                        ] else ...[
                          _buildPrimaryDrawButton(),
                          if (showReadyShortcut) ...[
                            const SizedBox(height: 10),
                            _buildReadyRoomsPill(),
                          ],
                          if (onOpenPlan != null ||
                              onImportRoomFile != null) ...[
                            const SizedBox(height: 12),
                            _buildStandaloneSecondaryRow(),
                          ],
                        ],
                      ],
                    ),
                  ),
                  if (onDismiss != null)
                    Positioned(
                      top: 10,
                      right: 10,
                      child: IconButton(
                        key: const ValueKey('start-card-dismiss'),
                        onPressed: onDismiss,
                        tooltip: 'Dismiss',
                        icon: const Icon(Icons.close, size: 18),
                        color: PlannerColors.inkSecondary,
                        style: IconButton.styleFrom(
                          minimumSize: const Size(34, 34),
                          padding: const EdgeInsets.all(6),
                          hoverColor: PlannerColors.surfaceMuted,
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildPrimaryScanButton() {
    return SizedBox(
      height: 48,
      child: FilledButton.icon(
        key: const ValueKey('start-card-scan-room'),
        onPressed: onScanFromPhotos,
        style: FilledButton.styleFrom(
          backgroundColor: PlannerColors.primary,
          foregroundColor: Colors.white,
          shape: const StadiumBorder(),
          elevation: 0,
          textStyle: const TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
        ),
        icon: const Icon(Icons.photo_camera_outlined, size: 20),
        label: Text(_effectiveScanLabel),
      ),
    );
  }

  Widget _buildPrimaryDrawButton() {
    return SizedBox(
      height: 48,
      child: FilledButton.icon(
        key: const ValueKey('start-card-draw-manually'),
        onPressed: onDrawManually,
        style: FilledButton.styleFrom(
          backgroundColor: PlannerColors.primary,
          foregroundColor: Colors.white,
          shape: const StadiumBorder(),
          elevation: 0,
          textStyle: const TextStyle(fontSize: 15, fontWeight: FontWeight.w600),
        ),
        icon: const Icon(Icons.edit_outlined, size: 20),
        label: const Text('Draw manually'),
      ),
    );
  }

  Widget _buildReadyRoomsPill() {
    final label =
        '$readyRoomCount scanned ${readyRoomCount == 1 ? 'room' : 'rooms'} ready to place';
    return SizedBox(
      height: 42,
      child: TextButton.icon(
        key: const ValueKey('start-card-ready-rooms'),
        onPressed: onOpenReadyRooms,
        style: TextButton.styleFrom(
          backgroundColor: PlannerColors.primarySubtle,
          foregroundColor: PlannerColors.primarySubtleInk,
          shape: StadiumBorder(
            side: BorderSide(
              color: PlannerColors.primary.withValues(alpha: 0.16),
            ),
          ),
          padding: const EdgeInsets.symmetric(horizontal: 16),
          textStyle: const TextStyle(
            fontSize: 13.5,
            fontWeight: FontWeight.w600,
          ),
        ),
        icon: const Icon(Icons.layers_outlined, size: 17),
        label: Text(label),
      ),
    );
  }

  Widget _buildHostedSecondaryRow() {
    return Wrap(
      alignment: WrapAlignment.center,
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 10,
      runSpacing: 8,
      children: [
        OutlinedButton.icon(
          key: const ValueKey('start-card-draw-manually'),
          onPressed: onDrawManually,
          style: OutlinedButton.styleFrom(
            foregroundColor: PlannerColors.ink,
            backgroundColor: PlannerColors.surface,
            side: const BorderSide(color: PlannerColors.hairline),
            shape: const StadiumBorder(),
            minimumSize: const Size(0, 40),
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
            textStyle: const TextStyle(
              fontSize: 13.5,
              fontWeight: FontWeight.w600,
            ),
          ),
          icon: const Icon(Icons.edit_outlined, size: 17),
          label: const Text('Draw manually'),
        ),
        if (onOpenPlan != null)
          TextButton.icon(
            key: const ValueKey('start-card-open-plan'),
            onPressed: onOpenPlan,
            style: TextButton.styleFrom(
              foregroundColor: PlannerColors.inkSecondary,
              shape: const StadiumBorder(),
              minimumSize: const Size(0, 40),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              textStyle: const TextStyle(
                fontSize: 13.5,
                fontWeight: FontWeight.w500,
              ),
            ),
            icon: const Icon(Icons.folder_open_outlined, size: 17),
            label: const Text('Open a plan'),
          ),
      ],
    );
  }

  Widget _buildStandaloneSecondaryRow() {
    return Wrap(
      alignment: WrapAlignment.center,
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 8,
      runSpacing: 6,
      children: [
        if (onOpenPlan != null)
          TextButton.icon(
            key: const ValueKey('start-card-open-plan'),
            onPressed: onOpenPlan,
            style: TextButton.styleFrom(
              foregroundColor: PlannerColors.inkSecondary,
              shape: const StadiumBorder(),
              minimumSize: const Size(0, 38),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              textStyle: const TextStyle(
                fontSize: 13.5,
                fontWeight: FontWeight.w500,
              ),
            ),
            icon: const Icon(Icons.folder_open_outlined, size: 17),
            label: const Text('Open a plan'),
          ),
        if (onImportRoomFile != null)
          TextButton.icon(
            key: const ValueKey('start-card-import-room'),
            onPressed: onImportRoomFile,
            style: TextButton.styleFrom(
              foregroundColor: PlannerColors.inkSecondary,
              shape: const StadiumBorder(),
              minimumSize: const Size(0, 38),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
              textStyle: const TextStyle(
                fontSize: 13.5,
                fontWeight: FontWeight.w500,
              ),
            ),
            icon: const Icon(Icons.upload_file_outlined, size: 17),
            label: const Text('Import room'),
          ),
      ],
    );
  }
}

class _IsometricRoomIllustration extends StatelessWidget {
  const _IsometricRoomIllustration({required this.showScanAccent});

  final bool showScanAccent;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      width: 220,
      height: 128,
      child: CustomPaint(
        painter: _IsometricRoomPainter(showScanAccent: showScanAccent),
      ),
    );
  }
}

class _IsometricRoomPainter extends CustomPainter {
  const _IsometricRoomPainter({required this.showScanAccent});

  final bool showScanAccent;

  @override
  void paint(Canvas canvas, Size size) {
    // Design coordinate space: 220 x 128.
    canvas.save();
    canvas.scale(size.width / 220.0, size.height / 128.0);

    // Isometric room projection helper:
    // u in [0, 1] runs along the left wall (back-center -> front-left),
    // v in [0, 1] runs along the right wall (back-center -> front-right),
    // z in [0, 1] runs vertically upward.
    const origin = Offset(110, 56);
    const uVec = Offset(-64, 31);
    const vVec = Offset(64, 31);
    const wallHeight = 46.0;

    Offset iso(double u, double v, [double z = 0]) {
      return Offset(
        origin.dx + u * uVec.dx + v * vVec.dx,
        origin.dy + u * uVec.dy + v * vVec.dy - z * wallHeight,
      );
    }

    // Soft ambient shadow beneath the architectural cutaway.
    final ambientShadow = Paint()
      ..color = PlannerColors.ink.withValues(alpha: 0.06)
      ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 8);
    canvas.drawOval(
      Rect.fromCenter(center: const Offset(110, 97), width: 146, height: 42),
      ambientShadow,
    );

    // 3D floor slab thickness (left and right visible front edges).
    const slabDepth = 6.0;
    final p00 = iso(0, 0);
    final p10 = iso(1, 0);
    final p11 = iso(1, 1);
    final p01 = iso(0, 1);

    final leftSlab = Path()
      ..moveTo(p10.dx, p10.dy)
      ..lineTo(p11.dx, p11.dy)
      ..lineTo(p11.dx, p11.dy + slabDepth)
      ..lineTo(p10.dx, p10.dy + slabDepth)
      ..close();
    canvas.drawPath(leftSlab, Paint()..color = const Color(0xFFCBB18E));

    final rightSlab = Path()
      ..moveTo(p11.dx, p11.dy)
      ..lineTo(p01.dx, p01.dy)
      ..lineTo(p01.dx, p01.dy + slabDepth)
      ..lineTo(p11.dx, p11.dy + slabDepth)
      ..close();
    canvas.drawPath(rightSlab, Paint()..color = const Color(0xFFB89B75));

    // Warm oak floor diamond.
    final floorPath = Path()
      ..moveTo(p00.dx, p00.dy)
      ..lineTo(p10.dx, p10.dy)
      ..lineTo(p11.dx, p11.dy)
      ..lineTo(p01.dx, p01.dy)
      ..close();
    final floorPaint = Paint()
      ..shader = const LinearGradient(
        begin: Alignment.topLeft,
        end: Alignment.bottomRight,
        colors: [Color(0xFFEDDDC3), Color(0xFFDEC39D)],
      ).createShader(const Rect.fromLTWH(44, 54, 132, 66));
    canvas.drawPath(floorPath, floorPaint);

    // Subtle oak plank seams running parallel to v.
    final plankPaint = Paint()
      ..color = const Color(0xFFC9AA80).withValues(alpha: 0.45)
      ..strokeWidth = 0.8;
    for (var i = 1; i <= 5; i++) {
      final t = i / 6.0;
      canvas.drawLine(iso(t, 0.02), iso(t, 0.98), plankPaint);
    }

    // Left sunlit cream wall.
    final leftWall = Path()
      ..moveTo(iso(0, 0, 0).dx, iso(0, 0, 0).dy)
      ..lineTo(iso(1, 0, 0).dx, iso(1, 0, 0).dy)
      ..lineTo(iso(1, 0, 1).dx, iso(1, 0, 1).dy)
      ..lineTo(iso(0, 0, 1).dx, iso(0, 0, 1).dy)
      ..close();
    canvas.drawPath(
      leftWall,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [Color(0xFFFDFBF7), Color(0xFFF3ECE1)],
        ).createShader(const Rect.fromLTWH(44, 10, 68, 82)),
    );

    // Right warm limestone wall (slightly shaded for depth).
    final rightWall = Path()
      ..moveTo(iso(0, 0, 0).dx, iso(0, 0, 0).dy)
      ..lineTo(iso(0, 1, 0).dx, iso(0, 1, 0).dy)
      ..lineTo(iso(0, 1, 1).dx, iso(0, 1, 1).dy)
      ..lineTo(iso(0, 0, 1).dx, iso(0, 0, 1).dy)
      ..close();
    canvas.drawPath(
      rightWall,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [Color(0xFFF5EFE6), Color(0xFFE9E0D3)],
        ).createShader(const Rect.fromLTWH(110, 10, 68, 82)),
    );

    // Subtle top wall thickness bevels.
    final wallEdgeStroke = Paint()
      ..color = const Color(0xFFD4C9B9)
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.1
      ..strokeJoin = StrokeJoin.round;
    canvas.drawPath(leftWall, wallEdgeStroke);
    canvas.drawPath(rightWall, wallEdgeStroke);

    // Sleek window on left wall.
    final wTL = iso(0.24, 0, 0.78);
    final wTR = iso(0.74, 0, 0.78);
    final wBR = iso(0.74, 0, 0.28);
    final wBL = iso(0.24, 0, 0.28);

    final windowPath = Path()
      ..moveTo(wTL.dx, wTL.dy)
      ..lineTo(wTR.dx, wTR.dy)
      ..lineTo(wBR.dx, wBR.dy)
      ..lineTo(wBL.dx, wBL.dy)
      ..close();
    canvas.drawPath(
      windowPath,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [Color(0xFFDDF0F0), Color(0xFFF7FBF8)],
        ).createShader(windowPath.getBounds()),
    );
    // Window frame & slim center mullion.
    canvas.drawPath(
      windowPath,
      Paint()
        ..color = const Color(0xFFC5B9A8)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.4
        ..strokeJoin = StrokeJoin.round,
    );
    canvas.drawLine(
      iso(0.49, 0, 0.78),
      iso(0.49, 0, 0.28),
      Paint()
        ..color = const Color(0xFFD5CBBC)
        ..strokeWidth = 1.0,
    );

    // Soft daylight patch cast from the window onto the warm oak floor.
    final daylightPath = Path()
      ..moveTo(iso(0.26, 0.01).dx, iso(0.26, 0.01).dy)
      ..lineTo(iso(0.74, 0.01).dx, iso(0.74, 0.01).dy)
      ..lineTo(iso(0.84, 0.56).dx, iso(0.84, 0.56).dy)
      ..lineTo(iso(0.36, 0.56).dx, iso(0.36, 0.56).dy)
      ..close();
    canvas.drawPath(
      daylightPath,
      Paint()
        ..shader = LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [
            const Color(0xFFFFFDF7).withValues(alpha: 0.52),
            const Color(0xFFFFFDF7).withValues(alpha: 0.06),
          ],
        ).createShader(daylightPath.getBounds()),
    );

    // Subtle cream woven rug under the seating area.
    final rugPath = Path()
      ..moveTo(iso(0.30, 0.26).dx, iso(0.30, 0.26).dy)
      ..lineTo(iso(0.80, 0.26).dx, iso(0.80, 0.26).dy)
      ..lineTo(iso(0.80, 0.80).dx, iso(0.80, 0.80).dy)
      ..lineTo(iso(0.30, 0.80).dx, iso(0.30, 0.80).dy)
      ..close();
    canvas.drawPath(
      rugPath,
      Paint()..color = const Color(0xFFF8F4EC).withValues(alpha: 0.92),
    );
    canvas.drawPath(
      rugPath,
      Paint()
        ..color = const Color(0xFFE2D8C8)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 0.8,
    );

    // Minimal warm linen sofa along the right wall.
    void drawBox({
      required double u0,
      required double u1,
      required double v0,
      required double v1,
      required double z0,
      required double z1,
      required Color topColor,
      required Color leftColor,
      required Color rightColor,
      Color? strokeColor,
    }) {
      final top = Path()
        ..moveTo(iso(u0, v0, z1).dx, iso(u0, v0, z1).dy)
        ..lineTo(iso(u1, v0, z1).dx, iso(u1, v0, z1).dy)
        ..lineTo(iso(u1, v1, z1).dx, iso(u1, v1, z1).dy)
        ..lineTo(iso(u0, v1, z1).dx, iso(u0, v1, z1).dy)
        ..close();
      final frontLeft = Path()
        ..moveTo(iso(u1, v0, z0).dx, iso(u1, v0, z0).dy)
        ..lineTo(iso(u1, v1, z0).dx, iso(u1, v1, z0).dy)
        ..lineTo(iso(u1, v1, z1).dx, iso(u1, v1, z1).dy)
        ..lineTo(iso(u1, v0, z1).dx, iso(u1, v0, z1).dy)
        ..close();
      final frontRight = Path()
        ..moveTo(iso(u0, v1, z0).dx, iso(u0, v1, z0).dy)
        ..lineTo(iso(u1, v1, z0).dx, iso(u1, v1, z0).dy)
        ..lineTo(iso(u1, v1, z1).dx, iso(u1, v1, z1).dy)
        ..lineTo(iso(u0, v1, z1).dx, iso(u0, v1, z1).dy)
        ..close();

      canvas.drawPath(frontLeft, Paint()..color = leftColor);
      canvas.drawPath(frontRight, Paint()..color = rightColor);
      canvas.drawPath(top, Paint()..color = topColor);
      if (strokeColor != null) {
        final s = Paint()
          ..color = strokeColor
          ..style = PaintingStyle.stroke
          ..strokeWidth = 0.7
          ..strokeJoin = StrokeJoin.round;
        canvas.drawPath(frontLeft, s);
        canvas.drawPath(frontRight, s);
        canvas.drawPath(top, s);
      }
    }

    // Soft sofa floor shadow.
    final sofaShadow = Path()
      ..moveTo(iso(0.06, 0.24).dx, iso(0.06, 0.24).dy)
      ..lineTo(iso(0.34, 0.24).dx, iso(0.34, 0.24).dy)
      ..lineTo(iso(0.34, 0.80).dx, iso(0.34, 0.80).dy)
      ..lineTo(iso(0.06, 0.80).dx, iso(0.06, 0.80).dy)
      ..close();
    canvas.drawPath(
      sofaShadow,
      Paint()..color = PlannerColors.ink.withValues(alpha: 0.08),
    );

    // Sofa backrest.
    drawBox(
      u0: 0.05,
      u1: 0.14,
      v0: 0.24,
      v1: 0.78,
      z0: 0.04,
      z1: 0.34,
      topColor: const Color(0xFFE7DED1),
      leftColor: const Color(0xFFD8CCBC),
      rightColor: const Color(0xFFCBBCA9),
      strokeColor: const Color(0xFFB9A994),
    );
    // Sofa seat cushion.
    drawBox(
      u0: 0.12,
      u1: 0.31,
      v0: 0.26,
      v1: 0.76,
      z0: 0.04,
      z1: 0.18,
      topColor: const Color(0xFFF1E9DD),
      leftColor: const Color(0xFFDFD4C4),
      rightColor: const Color(0xFFD0C2AF),
      strokeColor: const Color(0xFFC0B19D),
    );
    // Sofa armrests (back and front ends).
    drawBox(
      u0: 0.06,
      u1: 0.31,
      v0: 0.22,
      v1: 0.28,
      z0: 0.04,
      z1: 0.24,
      topColor: const Color(0xFFEAE1D4),
      leftColor: const Color(0xFFDAD0C0),
      rightColor: const Color(0xFFCCBDA9),
      strokeColor: const Color(0xFFBBA993),
    );
    drawBox(
      u0: 0.06,
      u1: 0.31,
      v0: 0.74,
      v1: 0.80,
      z0: 0.04,
      z1: 0.24,
      topColor: const Color(0xFFEAE1D4),
      leftColor: const Color(0xFFDAD0C0),
      rightColor: const Color(0xFFCCBDA9),
      strokeColor: const Color(0xFFBBA993),
    );

    // Round walnut coffee table on the rug.
    final tableCenter = iso(0.56, 0.54, 0.0);
    final tableTopCenter = iso(0.56, 0.54, 0.16);
    canvas.drawOval(
      Rect.fromCenter(center: tableCenter, width: 28, height: 15),
      Paint()..color = PlannerColors.ink.withValues(alpha: 0.10),
    );
    // Slim table legs.
    final legPaint = Paint()
      ..color = const Color(0xFF7B5D3E)
      ..strokeWidth = 1.4
      ..strokeCap = StrokeCap.round;
    canvas.drawLine(
      Offset(tableTopCenter.dx - 8, tableTopCenter.dy + 3),
      Offset(tableCenter.dx - 7, tableCenter.dy + 2),
      legPaint,
    );
    canvas.drawLine(
      Offset(tableTopCenter.dx + 8, tableTopCenter.dy + 3),
      Offset(tableCenter.dx + 7, tableCenter.dy + 2),
      legPaint,
    );
    canvas.drawLine(
      Offset(tableTopCenter.dx, tableTopCenter.dy + 5),
      Offset(tableCenter.dx, tableCenter.dy + 4),
      legPaint,
    );
    // Table rim thickness + top.
    canvas.drawOval(
      Rect.fromCenter(
        center: Offset(tableTopCenter.dx, tableTopCenter.dy + 2.0),
        width: 30,
        height: 15.5,
      ),
      Paint()..color = const Color(0xFFA77E52),
    );
    final tableTopRect = Rect.fromCenter(
      center: tableTopCenter,
      width: 30,
      height: 15.5,
    );
    canvas.drawOval(
      tableTopRect,
      Paint()
        ..shader = const LinearGradient(
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
          colors: [Color(0xFFD3AF84), Color(0xFFBA9163)],
        ).createShader(tableTopRect),
    );
    canvas.drawOval(
      tableTopRect,
      Paint()
        ..color = const Color(0xFF9F774B)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 0.8,
    );

    // Crisp outer hairline around the floor diamond.
    canvas.drawPath(
      floorPath,
      Paint()
        ..color = const Color(0xFFCBB696)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 0.9,
    );

    // Subtle emerald camera-frame accent framing the room.
    final frameColor = showScanAccent
        ? PlannerColors.primary.withValues(alpha: 0.72)
        : PlannerColors.primary.withValues(alpha: 0.34);
    final framePaint = Paint()
      ..color = frameColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.9
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;

    const left = 22.0;
    const right = 198.0;
    const top = 8.0;
    const bottom = 120.0;
    const arm = 13.0;
    const r = 4.0;

    // Top-left corner.
    canvas.drawPath(
      Path()
        ..moveTo(left, top + arm)
        ..lineTo(left, top + r)
        ..quadraticBezierTo(left, top, left + r, top)
        ..lineTo(left + arm, top),
      framePaint,
    );
    // Top-right corner.
    canvas.drawPath(
      Path()
        ..moveTo(right - arm, top)
        ..lineTo(right - r, top)
        ..quadraticBezierTo(right, top, right, top + r)
        ..lineTo(right, top + arm),
      framePaint,
    );
    // Bottom-left corner.
    canvas.drawPath(
      Path()
        ..moveTo(left, bottom - arm)
        ..lineTo(left, bottom - r)
        ..quadraticBezierTo(left, bottom, left + r, bottom)
        ..lineTo(left + arm, bottom),
      framePaint,
    );
    // Bottom-right corner.
    canvas.drawPath(
      Path()
        ..moveTo(right - arm, bottom)
        ..lineTo(right - r, bottom)
        ..quadraticBezierTo(right, bottom, right, bottom - r)
        ..lineTo(right, bottom - arm),
      framePaint,
    );

    // Small emerald focal dot near top-right frame corner when scanning is available.
    if (showScanAccent) {
      canvas.drawCircle(
        const Offset(right - 10, top + 10),
        3.0,
        Paint()..color = PlannerColors.primary,
      );
    }

    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _IsometricRoomPainter oldDelegate) =>
      oldDelegate.showScanAccent != showScanAccent;
}
