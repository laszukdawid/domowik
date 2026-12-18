import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'planner_theme.dart';

/// Active two-key shortcut prefix awaiting a follow-up key.
enum ChordPrefix { build, furnish }

/// High-level editor tool or catalog bucket activated by a keyboard shortcut.
enum ToolShortcutKind {
  select,
  buildWalls,
  buildDoors,
  buildWindows,
  buildStairs,
  buildScanRoom,
  furnishBucket,
  furnishSearch,
}

/// Resolved shortcut action produced by [ToolShortcutMatcher].
class ToolShortcutAction {
  const ToolShortcutAction(this.kind, {this.bucketId});

  final ToolShortcutKind kind;

  /// Non-null when [kind] is [ToolShortcutKind.furnishBucket].
  final String? bucketId;

  @override
  bool operator ==(Object other) =>
      other is ToolShortcutAction &&
      other.kind == kind &&
      other.bucketId == bucketId;

  @override
  int get hashCode => Object.hash(kind, bucketId);

  @override
  String toString() => 'ToolShortcutAction($kind, bucketId: $bucketId)';
}

/// Result of feeding one [LogicalKeyboardKey] into [ToolShortcutMatcher].
class ToolShortcutResolution {
  const ToolShortcutResolution({
    required this.handled,
    this.nextPrefix,
    this.action,
  });

  /// Whether the key event was consumed by the chord matcher.
  final bool handled;

  /// The prefix that should remain active after this key (null when resolved
  /// or cancelled).
  final ChordPrefix? nextPrefix;

  /// The concrete editor action to execute, if the chord completed.
  final ToolShortcutAction? action;
}

/// Pure, stateless matcher for single-key and two-key (`B *`, `F *`) editor
/// shortcuts:
///
/// - `S`: Select
/// - `/`: Open catalog & focus search
/// - `B` then `W`: Walls, `D`: Doors, `I`: Windows, `S`: Stairs, `R`: Scan room
/// - `F` then `A`: Appliances, `S`: Seating, `O`: Storage & shelves,
///   `T`: Tables & office, `B`: Beds, `L`: Lighting & power, `D`: Decor,
///   `F`: Search all items
abstract final class ToolShortcutMatcher {
  static ToolShortcutResolution match({
    required LogicalKeyboardKey key,
    required ChordPrefix? activePrefix,
    required bool hasModifier,
  }) {
    if (hasModifier) {
      return ToolShortcutResolution(handled: false, nextPrefix: activePrefix);
    }

    if (activePrefix != null) {
      if (key == LogicalKeyboardKey.escape) {
        return const ToolShortcutResolution(handled: true, nextPrefix: null);
      }
      if (activePrefix == ChordPrefix.build) {
        final action = switch (key) {
          LogicalKeyboardKey.keyW => const ToolShortcutAction(
            ToolShortcutKind.buildWalls,
          ),
          LogicalKeyboardKey.keyD => const ToolShortcutAction(
            ToolShortcutKind.buildDoors,
          ),
          LogicalKeyboardKey.keyI => const ToolShortcutAction(
            ToolShortcutKind.buildWindows,
          ),
          LogicalKeyboardKey.keyS => const ToolShortcutAction(
            ToolShortcutKind.buildStairs,
          ),
          LogicalKeyboardKey.keyR => const ToolShortcutAction(
            ToolShortcutKind.buildScanRoom,
          ),
          _ => null,
        };
        if (action != null) {
          return ToolShortcutResolution(
            handled: true,
            nextPrefix: null,
            action: action,
          );
        }
        // Pressing B again keeps the Build prefix alive; pressing F switches
        // to Furnish; any other key cancels the chord gently.
        if (key == LogicalKeyboardKey.keyB) {
          return const ToolShortcutResolution(
            handled: true,
            nextPrefix: ChordPrefix.build,
          );
        }
        if (key == LogicalKeyboardKey.keyF) {
          return const ToolShortcutResolution(
            handled: true,
            nextPrefix: ChordPrefix.furnish,
          );
        }
        return const ToolShortcutResolution(handled: true, nextPrefix: null);
      }

      // activePrefix == ChordPrefix.furnish
      final action = switch (key) {
        LogicalKeyboardKey.keyA => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'appliances',
        ),
        LogicalKeyboardKey.keyS => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'seating',
        ),
        LogicalKeyboardKey.keyO => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'storage',
        ),
        LogicalKeyboardKey.keyT => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'tables',
        ),
        LogicalKeyboardKey.keyB => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'beds',
        ),
        LogicalKeyboardKey.keyL => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'lighting',
        ),
        LogicalKeyboardKey.keyD => const ToolShortcutAction(
          ToolShortcutKind.furnishBucket,
          bucketId: 'decor',
        ),
        LogicalKeyboardKey.keyF => const ToolShortcutAction(
          ToolShortcutKind.furnishSearch,
        ),
        _ => null,
      };
      if (action != null) {
        return ToolShortcutResolution(
          handled: true,
          nextPrefix: null,
          action: action,
        );
      }
      if (key == LogicalKeyboardKey.keyB) {
        return const ToolShortcutResolution(
          handled: true,
          nextPrefix: ChordPrefix.build,
        );
      }
      return const ToolShortcutResolution(handled: true, nextPrefix: null);
    }

    // No active prefix yet.
    if (key == LogicalKeyboardKey.keyS) {
      return const ToolShortcutResolution(
        handled: true,
        nextPrefix: null,
        action: ToolShortcutAction(ToolShortcutKind.select),
      );
    }
    if (key == LogicalKeyboardKey.keyB) {
      return const ToolShortcutResolution(
        handled: true,
        nextPrefix: ChordPrefix.build,
      );
    }
    if (key == LogicalKeyboardKey.keyF) {
      return const ToolShortcutResolution(
        handled: true,
        nextPrefix: ChordPrefix.furnish,
      );
    }
    if (key == LogicalKeyboardKey.slash) {
      return const ToolShortcutResolution(
        handled: true,
        nextPrefix: null,
        action: ToolShortcutAction(ToolShortcutKind.furnishSearch),
      );
    }

    return const ToolShortcutResolution(handled: false, nextPrefix: null);
  }

  /// Returns `true` when focus currently belongs to a text editing widget, so
  /// bare letter shortcuts never steal typing.
  static bool isTextInputFocused() {
    final primary = FocusManager.instance.primaryFocus;
    final ctx = primary?.context;
    if (ctx == null) return false;
    if (ctx.widget is EditableText) return true;
    return ctx.findAncestorWidgetOfExactType<EditableText>() != null;
  }
}

/// Calm floating keycap HUD displayed at the bottom-center of the canvas while
/// a `B` (Build) or `F` (Furnish) chord prefix is active.
class ChordShortcutHud extends StatelessWidget {
  const ChordShortcutHud({
    super.key,
    required this.prefix,
    this.canAddStairs = true,
    this.canScanRoom = true,
    required this.onCancel,
  });

  final ChordPrefix prefix;
  final bool canAddStairs;
  final bool canScanRoom;
  final VoidCallback onCancel;

  @override
  Widget build(BuildContext context) {
    final isBuild = prefix == ChordPrefix.build;
    final items = isBuild
        ? <(String, String)>[
            ('W', 'Walls'),
            ('D', 'Doors'),
            ('I', 'Windows'),
            if (canAddStairs) ('S', 'Stairs'),
            if (canScanRoom) ('R', 'Scan room'),
          ]
        : const <(String, String)>[
            ('A', 'Appliances'),
            ('S', 'Seating'),
            ('O', 'Storage'),
            ('T', 'Tables'),
            ('B', 'Beds'),
            ('L', 'Lighting'),
            ('D', 'Decor'),
            ('F', 'Search'),
          ];

    return Material(
      key: const ValueKey('chord-shortcut-hud'),
      color: PlannerColors.ink.withValues(alpha: 0.94),
      elevation: 6,
      shadowColor: Colors.black.withValues(alpha: 0.24),
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        child: Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 10,
          runSpacing: 6,
          children: [
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                _KeyCap(label: isBuild ? 'B' : 'F', accent: true),
                const SizedBox(width: 6),
                Text(
                  isBuild ? 'Build' : 'Furnish',
                  style: const TextStyle(
                    color: Colors.white,
                    fontSize: 12.5,
                    fontWeight: FontWeight.w700,
                  ),
                ),
                const SizedBox(width: 4),
                Icon(
                  Icons.arrow_forward_rounded,
                  size: 13,
                  color: Colors.white.withValues(alpha: 0.6),
                ),
              ],
            ),
            for (final (k, label) in items)
              Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  _KeyCap(label: k),
                  const SizedBox(width: 4),
                  Text(
                    label,
                    style: TextStyle(
                      color: Colors.white.withValues(alpha: 0.9),
                      fontSize: 12,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ],
              ),
            InkWell(
              onTap: onCancel,
              borderRadius: BorderRadius.circular(6),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
                child: Text(
                  'Esc',
                  style: TextStyle(
                    color: Colors.white.withValues(alpha: 0.6),
                    fontSize: 11,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _KeyCap extends StatelessWidget {
  const _KeyCap({required this.label, this.accent = false});

  final String label;
  final bool accent;

  @override
  Widget build(BuildContext context) {
    return Container(
      constraints: const BoxConstraints(minWidth: 20, minHeight: 20),
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: accent
            ? PlannerColors.primary
            : Colors.white.withValues(alpha: 0.16),
        borderRadius: BorderRadius.circular(5),
        border: Border.all(
          color: accent
              ? PlannerColors.primarySubtle.withValues(alpha: 0.45)
              : Colors.white.withValues(alpha: 0.25),
        ),
      ),
      child: Text(
        label,
        style: const TextStyle(
          color: Colors.white,
          fontSize: 11,
          fontWeight: FontWeight.w700,
        ),
      ),
    );
  }
}
