import 'package:flutter/material.dart';

import 'editor_fonts.dart';

/// Shared warm architectural color and geometry tokens for the planner UI.
abstract final class PlannerColors {
  /// Warm architectural paper canvas background.
  static const Color canvas = Color(0xFFFAF8F4);

  /// Crisp card and toolbar surface.
  static const Color surface = Color(0xFFFFFFFF);

  /// Subtle recessed fill for pills and quiet containers.
  static const Color surfaceMuted = Color(0xFFF3EFE8);

  /// Warm architectural limestone backdrop for the 3D miniature stage.
  /// Matches the clear color in `frontend/renderer/src/lib.rs` and
  /// `frontend/linux/runner/scene_texture.cc` (`234, 229, 220`).
  static const Color stage3d = Color(0xFFEAE5DC);

  /// Primary charcoal ink for headings and body text.
  static const Color ink = Color(0xFF1C1917);

  /// Supporting warm stone ink for secondary labels and hints.
  static const Color inkSecondary = Color(0xFF6B655E);

  /// Subtle 1px hairline border and divider color.
  static const Color hairline = Color(0xFFE8E3DC);

  /// Deep architectural emerald for primary actions.
  static const Color primary = Color(0xFF176B52);

  /// Hover and pressed accent for primary actions.
  static const Color primaryHover = Color(0xFF125440);

  /// Soft tonal emerald fill for persistent secondary-primary controls.
  static const Color primarySubtle = Color(0xFFE8F3ED);

  /// High-contrast emerald ink paired with [primarySubtle].
  static const Color primarySubtleInk = Color(0xFF11523E);

  /// Warm amber accent for attention indicators and estimated values.
  static const Color amber = Color(0xFFA65D12);

  /// Soft warm amber tint for badges and callout pills.
  static const Color amberSubtle = Color(0xFFFFF4DF);

  /// Hairline border paired with [amberSubtle].
  static const Color amberBorder = Color(0xFFF2D29B);

  /// Destructive and error ink.
  static const Color danger = Color(0xFFC53030);

  /// Soft destructive container fill.
  static const Color dangerSubtle = Color(0xFFFDECEC);

  /// Standard card corner radius.
  static const double cardRadius = 16.0;

  /// Elevated dialog and start-card corner radius.
  static const double sheetRadius = 20.0;
}

/// Builds the warm architectural Material 3 theme for the planner editor.
ThemeData buildPlannerTheme() {
  final baseScheme = ColorScheme.fromSeed(
    seedColor: PlannerColors.primary,
    brightness: Brightness.light,
  );

  final colorScheme = baseScheme.copyWith(
    primary: PlannerColors.primary,
    onPrimary: Colors.white,
    primaryContainer: PlannerColors.primarySubtle,
    onPrimaryContainer: PlannerColors.primarySubtleInk,
    secondary: PlannerColors.inkSecondary,
    onSecondary: Colors.white,
    secondaryContainer: PlannerColors.surfaceMuted,
    onSecondaryContainer: PlannerColors.ink,
    surface: PlannerColors.surface,
    onSurface: PlannerColors.ink,
    onSurfaceVariant: PlannerColors.inkSecondary,
    surfaceContainerLowest: PlannerColors.surface,
    surfaceContainerLow: PlannerColors.canvas,
    surfaceContainer: PlannerColors.surfaceMuted,
    surfaceContainerHigh: const Color(0xFFECE6DC),
    surfaceContainerHighest: const Color(0xFFE5DFD5),
    outline: const Color(0xFFD5CEC4),
    outlineVariant: PlannerColors.hairline,
    error: PlannerColors.danger,
    onError: Colors.white,
    errorContainer: PlannerColors.dangerSubtle,
    onErrorContainer: const Color(0xFF8B1E1E),
  );

  const textStyleBase = TextStyle(
    fontFamily: editorFontFamily,
    fontFamilyFallback: editorFontFallback,
  );

  return ThemeData(
    useMaterial3: true,
    fontFamily: editorFontFamily,
    fontFamilyFallback: editorFontFallback,
    colorScheme: colorScheme,
    scaffoldBackgroundColor: PlannerColors.canvas,
    dividerColor: PlannerColors.hairline,
    dividerTheme: const DividerThemeData(
      color: PlannerColors.hairline,
      thickness: 1,
      space: 1,
    ),
    cardTheme: CardThemeData(
      color: PlannerColors.surface,
      elevation: 0,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(PlannerColors.cardRadius),
        side: const BorderSide(color: PlannerColors.hairline),
      ),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: PlannerColors.surface,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(PlannerColors.sheetRadius),
        side: const BorderSide(color: PlannerColors.hairline),
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: ButtonStyle(
        backgroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.disabled)) {
            return PlannerColors.surfaceMuted;
          }
          if (states.contains(WidgetState.hovered) ||
              states.contains(WidgetState.pressed)) {
            return PlannerColors.primaryHover;
          }
          return PlannerColors.primary;
        }),
        foregroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.disabled)) {
            return PlannerColors.inkSecondary.withValues(alpha: 0.6);
          }
          return Colors.white;
        }),
        shape: const WidgetStatePropertyAll<OutlinedBorder>(StadiumBorder()),
        padding: const WidgetStatePropertyAll<EdgeInsetsGeometry>(
          EdgeInsets.symmetric(horizontal: 18, vertical: 11),
        ),
        textStyle: WidgetStatePropertyAll<TextStyle>(
          textStyleBase.copyWith(fontSize: 14, fontWeight: FontWeight.w600),
        ),
        elevation: const WidgetStatePropertyAll<double>(0),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        foregroundColor: PlannerColors.ink,
        backgroundColor: PlannerColors.surface,
        side: const BorderSide(color: PlannerColors.hairline),
        shape: const StadiumBorder(),
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
        textStyle: textStyleBase.copyWith(
          fontSize: 14,
          fontWeight: FontWeight.w600,
        ),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        foregroundColor: PlannerColors.ink,
        shape: const StadiumBorder(),
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
        textStyle: textStyleBase.copyWith(
          fontSize: 14,
          fontWeight: FontWeight.w500,
        ),
      ),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: PlannerColors.surface,
      surfaceTintColor: Colors.transparent,
      elevation: 4,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: const BorderSide(color: PlannerColors.hairline),
      ),
    ),
    tooltipTheme: TooltipThemeData(
      decoration: BoxDecoration(
        color: PlannerColors.ink,
        borderRadius: BorderRadius.circular(8),
      ),
      textStyle: textStyleBase.copyWith(
        color: Colors.white,
        fontSize: 12,
        fontWeight: FontWeight.w500,
      ),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
    ),
  );
}
