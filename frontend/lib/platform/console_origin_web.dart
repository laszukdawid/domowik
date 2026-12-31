import 'dart:js_interop';

/// HTML `<meta>` or build define naming the trusted HomeHero Console origin
/// for item detail links.
const homeHeroConsoleUrlSetting = 'DOMOWIK_HOMEHERO_CONSOLE_URL';

/// Configured HomeHero Console origin override from
/// `<meta name="domowik-homehero-console-url" content="...">` (injected by the
/// hosting service) or `--dart-define=DOMOWIK_HOMEHERO_CONSOLE_URL=...`, or
/// `null` when unset. An explicitly empty value fails closed.
String? configuredHomeHeroConsoleOrigin() =>
    _document
        .querySelector('meta[name="domowik-homehero-console-url"]')
        ?.getAttribute('content') ??
    (const bool.hasEnvironment(homeHeroConsoleUrlSetting)
        ? const String.fromEnvironment(homeHeroConsoleUrlSetting)
        : null);

@JS('document')
external _Document get _document;

extension type _Document(JSObject _) implements JSObject {
  external _Element? querySelector(String selector);
}

extension type _Element(JSObject _) implements JSObject {
  external String? getAttribute(String name);
}
