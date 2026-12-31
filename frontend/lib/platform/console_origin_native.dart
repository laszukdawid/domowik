import 'dart:io';

/// Environment variable or build define naming the trusted HomeHero Console
/// origin for item detail links.
const homeHeroConsoleUrlSetting = 'DOMOWIK_HOMEHERO_CONSOLE_URL';

/// Configured HomeHero Console origin override from `Platform.environment` or
/// `--dart-define=DOMOWIK_HOMEHERO_CONSOLE_URL=...`, or `null` when unset.
/// An explicitly empty value fails closed (refuses item links).
String? configuredHomeHeroConsoleOrigin() =>
    Platform.environment[homeHeroConsoleUrlSetting] ??
    (const bool.hasEnvironment(homeHeroConsoleUrlSetting)
        ? const String.fromEnvironment(homeHeroConsoleUrlSetting)
        : null);
