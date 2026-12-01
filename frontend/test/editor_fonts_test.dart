// The browser editor draws its text with the bundled Roboto and Noto Sans
// Symbols 2 subset and loads no other font (ADR 0012 §6), so a character the
// editor's own source uses and neither has would draw as a box. Coverage alone
// does not prove a style names the covering font; the release probe draws
// these characters through both a painter and a widget for that. The release probe catches that only
// for text it happens to draw; this test checks every character in lib/.
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_editor/editor_fonts.dart';
import 'package:flutter_test/flutter_test.dart';

/// Code points mapped by an OpenType `cmap` table (format 4 BMP and format 12
/// full Unicode range subtables).
Set<int> _cmapTable(Uint8List bytes, [int cmap = 0]) {
  final data = ByteData.sublistView(bytes);
  final covered = <int>{};
  final subtables = data.getUint16(cmap + 2);
  for (var i = 0; i < subtables; i++) {
    final at = cmap + data.getUint32(cmap + 4 + 8 * i + 4);
    switch (data.getUint16(at)) {
      case 4:
        final segments = data.getUint16(at + 6) ~/ 2;
        final ends = at + 14;
        final starts = ends + 2 * segments + 2;
        final deltas = starts + 2 * segments;
        final offsets = deltas + 2 * segments;
        for (var s = 0; s < segments; s++) {
          final end = data.getUint16(ends + 2 * s);
          final start = data.getUint16(starts + 2 * s);
          final delta = data.getUint16(deltas + 2 * s);
          final offset = data.getUint16(offsets + 2 * s);
          for (var c = start; c <= end && c != 0xFFFF; c++) {
            var glyph = 0;
            if (offset == 0) {
              glyph = (c + delta) & 0xFFFF;
            } else {
              final index = offsets + 2 * s + offset + 2 * (c - start);
              final raw = data.getUint16(index);
              if (raw != 0) glyph = (raw + delta) & 0xFFFF;
            }
            if (glyph != 0) covered.add(c);
          }
        }
      case 12:
        final groups = data.getUint32(at + 12);
        for (var g = 0; g < groups; g++) {
          final group = at + 16 + 12 * g;
          final start = data.getUint32(group);
          final end = data.getUint32(group + 4);
          if (data.getUint32(group + 8) == 0) continue;
          for (var c = start; c <= end; c++) {
            covered.add(c);
          }
        }
    }
  }
  return covered;
}

/// The code points an OpenType font's Unicode cmap maps to a glyph, read from
/// the format 4 (BMP) and format 12 (full range) subtables.
Set<int> _cmap(Uint8List bytes) {
  final data = ByteData.sublistView(bytes);
  final tables = data.getUint16(4);
  int? cmap;
  for (var i = 0; i < tables; i++) {
    final record = 12 + 16 * i;
    if (String.fromCharCodes(bytes, record, record + 4) == 'cmap') {
      cmap = data.getUint32(record + 8);
    }
  }
  if (cmap == null) throw const FormatException('no cmap table');
  return _cmapTable(bytes, cmap);
}

// W3C WOFF2 Table 1: Known Table Tags (indices 0..62).
const _woff2KnownTags = <String>[
  'cmap', 'head', 'hhea', 'hmtx', 'maxp', 'name', 'OS/2', 'post',
  'cvt ', 'fpgm', 'glyf', 'loca', 'prep', 'CFF ', 'VORG', 'EBDT',
  'EBLC', 'gasp', 'hdmx', 'kern', 'LTSH', 'PCLT', 'VDMX', 'vhea',
  'vmtx', 'BASE', 'GDEF', 'GPOS', 'GSUB', 'EBSC', 'JSTF', 'MATH',
  'CBDT', 'CBLC', 'COLR', 'CPAL', 'SVG ', 'sbix', 'acnt', 'avar',
  'bdat', 'bloc', 'bsln', 'cvar', 'fdsc', 'feat', 'fmtx', 'fvar',
  'gvar', 'hsty', 'just', 'lcar', 'mort', 'morx', 'opbd', 'prop',
  'trak', 'Zapf', 'Silf', 'Glat', 'Gloc', 'Feat', 'Sill',
];

class _Woff2TableEntry {
  const _Woff2TableEntry({
    required this.tag,
    required this.streamOffset,
    required this.streamLength,
    required this.origLength,
    required this.transformed,
  });

  final String tag;
  final int streamOffset;
  final int streamLength;
  final int origLength;
  final bool transformed;
}

class _Woff2Header {
  const _Woff2Header({
    required this.signature,
    required this.flavor,
    required this.length,
    required this.numTables,
    required this.totalSfntSize,
    required this.totalCompressedSize,
    required this.streamOffset,
    required this.tables,
  });

  final String signature;
  final int flavor;
  final int length;
  final int numTables;
  final int totalSfntSize;
  final int totalCompressedSize;
  final int streamOffset;
  final Map<String, _Woff2TableEntry> tables;
}

(int, int) _readUintBase128(Uint8List bytes, int offset) {
  var accum = 0;
  for (var i = 0; i < 5; i++) {
    final byte = bytes[offset + i];
    if (i == 0 && byte == 0x80) {
      throw const FormatException('invalid UIntBase128 leading zero');
    }
    if ((accum & 0xFE000000) != 0) {
      throw const FormatException('UIntBase128 overflow');
    }
    accum = (accum << 7) | (byte & 0x7F);
    if ((byte & 0x80) == 0) {
      return (accum, offset + i + 1);
    }
  }
  throw const FormatException('UIntBase128 exceeds 5 bytes');
}

_Woff2Header _parseWoff2(Uint8List bytes) {
  if (bytes.length < 48) {
    throw const FormatException('file shorter than 48-byte WOFF2 header');
  }
  final data = ByteData.sublistView(bytes);
  final signature = String.fromCharCodes(bytes, 0, 4);
  if (signature != 'wOF2') {
    throw FormatException('expected wOF2 signature, got $signature');
  }
  final flavor = data.getUint32(4);
  final length = data.getUint32(8);
  final numTables = data.getUint16(12);
  final totalSfntSize = data.getUint32(16);
  final totalCompressedSize = data.getUint32(20);

  var pos = 48;
  var streamPos = 0;
  final tables = <String, _Woff2TableEntry>{};
  for (var i = 0; i < numTables; i++) {
    final flags = bytes[pos++];
    final tagIndex = flags & 0x3F;
    final transformVersion = (flags >> 6) & 0x03;
    final String tag;
    if (tagIndex == 63) {
      tag = String.fromCharCodes(bytes, pos, pos + 4);
      pos += 4;
    } else {
      tag = _woff2KnownTags[tagIndex];
    }
    final (origLength, afterOrig) = _readUintBase128(bytes, pos);
    pos = afterOrig;
    final isGlyfOrLoca = tag == 'glyf' || tag == 'loca';
    final hasTransform = isGlyfOrLoca
        ? transformVersion == 0
        : transformVersion != 0;
    var streamLength = origLength;
    if (hasTransform) {
      final (txLength, afterTx) = _readUintBase128(bytes, pos);
      pos = afterTx;
      streamLength = txLength;
    }
    tables[tag] = _Woff2TableEntry(
      tag: tag,
      streamOffset: streamPos,
      streamLength: streamLength,
      origLength: origLength,
      transformed: hasTransform,
    );
    streamPos += streamLength;
  }

  return _Woff2Header(
    signature: signature,
    flavor: flavor,
    length: length,
    numTables: numTables,
    totalSfntSize: totalSfntSize,
    totalCompressedSize: totalCompressedSize,
    streamOffset: pos,
    tables: tables,
  );
}

Future<Uint8List?> _tryDecompressStdin(
  String executable,
  List<String> args,
  Uint8List input,
) async {
  try {
    final proc = await Process.start(executable, args);
    final stdoutFuture = proc.stdout.fold<BytesBuilder>(
      BytesBuilder(copy: false),
      (b, chunk) => b..add(chunk),
    );
    final stderrFuture = proc.stderr.drain<void>();
    final stdinDone = proc.stdin.done.catchError((_) {});
    try {
      proc.stdin.add(input);
      await proc.stdin.close();
    } on IOException {
      // Child exited before consuming stdin (e.g. missing tool or bad exit).
    }
    await stdinDone;
    final exitCode = await proc.exitCode;
    final out = (await stdoutFuture).takeBytes();
    await stderrFuture;
    if (exitCode == 0 && out.isNotEmpty) return out;
  } on IOException {
    return null;
  }
  return null;
}

Future<Set<int>?> _cmapWoff2(Uint8List bytes) async {
  final header = _parseWoff2(bytes);
  final cmapEntry = header.tables['cmap'];
  if (cmapEntry == null) throw const FormatException('WOFF2 has no cmap table');
  if (cmapEntry.transformed) {
    throw const FormatException('unexpected transformed cmap table');
  }
  final compressed = Uint8List.sublistView(
    bytes,
    header.streamOffset,
    header.streamOffset + header.totalCompressedSize,
  );

  Uint8List? decompressed;
  for (final (exe, args) in const <(String, List<String>)>[
    ('brotli', ['-d']),
    (
      'node',
      [
        '-e',
        'process.stdout.write('
            'require("zlib").brotliDecompressSync(require("fs").readFileSync(0)))',
      ],
    ),
    (
      'python3',
      [
        '-c',
        'import brotli, sys; '
            'sys.stdout.buffer.write(brotli.decompress(sys.stdin.buffer.read()))',
      ],
    ),
  ]) {
    decompressed = await _tryDecompressStdin(exe, args, compressed);
    if (decompressed != null) break;
  }

  if (decompressed != null) {
    final cmapBytes = Uint8List.sublistView(
      decompressed,
      cmapEntry.streamOffset,
      cmapEntry.streamOffset + cmapEntry.streamLength,
    );
    return _cmapTable(cmapBytes);
  }

  // Last resort: decompress the full WOFF2 container with woff2_decompress.
  final tmp = await Directory.systemTemp.createTemp('domowik_woff2_test_');
  try {
    final woff2File = File('${tmp.path}/font.woff2');
    await woff2File.writeAsBytes(bytes);
    final res = await Process.run('woff2_decompress', [woff2File.path]);
    if (res.exitCode == 0) {
      final ttfFile = File('${tmp.path}/font.ttf');
      if (ttfFile.existsSync()) {
        return _cmap(ttfFile.readAsBytesSync());
      }
    }
  } on ProcessException {
    // No external Brotli/WOFF2 decoder available on this host.
  } finally {
    await tmp.delete(recursive: true);
  }

  return null;
}

void main() {
  test('desktop builds name no family and no fallback', () {
    expect(editorFontFamily, isNull);
    expect(editorFontFallback, isNull);
  });

  test('pubspec declares only the symbols subset, with its licence', () {
    final pubspec = File('pubspec.yaml').readAsStringSync();
    expect(
      pubspec,
      contains(
        '    - family: Noto Sans Symbols 2 Subset\n'
        '      fonts:\n'
        '        - asset: assets/fonts/NotoSansSymbols2-Subset.ttf\n'
        '  licenses:\n'
        '    - assets/fonts/NotoSansSymbols2-NOTICES.txt',
      ),
    );
    // A native bundle registering a family named Roboto would change Linux
    // typography, whose default theme names Roboto.
    expect(pubspec, isNot(contains('family: Roboto')));
    // Flutter's NOTICES entry format: package name, a blank line, the text.
    expect(
      File('assets/fonts/NotoSansSymbols2-NOTICES.txt').readAsStringSync(),
      'Noto Sans Symbols 2 Subset\n\n'
      '${File('assets/fonts/NotoSansSymbols2-OFL.txt').readAsStringSync()}',
    );
  });

  test('Roboto is a valid WOFF2 font placed for the web engine', () {
    final robotoFile = File('assets/fonts/Roboto-Regular.woff2');
    expect(robotoFile.existsSync(), isTrue);
    expect(File('assets/fonts/Roboto-Regular.ttf').existsSync(), isFalse);
    final bytes = robotoFile.readAsBytesSync();
    final header = _parseWoff2(bytes);
    expect(header.signature, 'wOF2');
    expect(header.flavor, 0x00010000); // TrueType outlines
    expect(header.length, bytes.length);
    expect(header.totalCompressedSize, greaterThan(0));
    expect(
      header.streamOffset + header.totalCompressedSize,
      lessThanOrEqualTo(bytes.length),
    );
    // Genuine WOFF2 compression should shrink Roboto well below half its
    // uncompressed SFNT size (349 KB -> ~136 KB, >60% reduction).
    expect(header.length * 2, lessThan(header.totalSfntSize));
    expect(header.tables.keys, containsAll(['cmap', 'name', 'glyf', 'head']));

    final modules = File('scripts/build-web-modules.sh').readAsStringSync();
    expect(modules, contains('assets/fonts/Roboto-Regular.woff2'));
    expect(modules, isNot(contains('Roboto-Regular.ttf')));
  });

  test('Roboto is placed where the installed web engine loads it from', () {
    final root = Platform.environment['FLUTTER_ROOT'];
    final engine = File(
      '$root/bin/cache/flutter_web_sdk/lib/_engine/engine/canvaskit/fonts.dart',
    );
    if (root == null || !engine.existsSync()) {
      markTestSkipped('the Flutter web SDK is not installed');
      return;
    }
    final url = RegExp(
      r"_robotoUrl =\s*'\$\{configuration\.fontFallbackBaseUrl\}([^']+)'",
    ).firstMatch(engine.readAsStringSync());
    expect(url, isNotNull, reason: 'the engine no longer loads Roboto so');
    final path = url!.group(1)!;
    final slash = path.lastIndexOf('/');
    final modules = File('scripts/build-web-modules.sh').readAsStringSync();
    expect(
      modules,
      contains('roboto_dir=fallback-fonts/${path.substring(0, slash)}\n'),
    );
    expect(modules, contains('roboto_file=${path.substring(slash + 1)}\n'));
    // CanvasKit fetches the path as given; skwasm under assets/.
    final probe = File('scripts/web-probe.sh').readAsStringSync();
    expect(probe, contains('  fallback-fonts/$path'));
    expect(probe, contains('  assets/fallback-fonts/$path'));
    expect(modules, contains(r'for dir in "$roboto_dir" "assets/$roboto_dir"'));
    expect(
      File('web/flutter_bootstrap.js').readAsStringSync(),
      contains('fontFallbackBaseUrl: "fallback-fonts/",'),
    );
  });

  test('the bundled fonts have every character the editor source uses', () async {
    final symbols = _cmap(
      File('assets/fonts/NotoSansSymbols2-Subset.ttf').readAsBytesSync(),
    );
    expect(symbols, {0x2318});

    final roboto = await _cmapWoff2(
      File('assets/fonts/Roboto-Regular.woff2').readAsBytesSync(),
    );
    if (roboto == null) {
      const diagnostic =
          'install brotli, node, python3-brotli, or woff2_decompress on PATH '
          'to decode Roboto-Regular.woff2 cmap coverage';
      final requireDecode =
          Platform.environment['CI'] == 'true' ||
          Platform.environment['DOMOWIK_REQUIRE_WOFF2_CMAP'] == '1';
      if (requireDecode) {
        fail('WOFF2 cmap decode required in CI: $diagnostic');
      }
      markTestSkipped('no Brotli/WOFF2 decoder on PATH ($diagnostic)');
      return;
    }
    // A check of the reader itself: Polish letters, Greek and Cyrillic are in
    // Roboto, ⌘ is not, and the subset holds ⌘ alone.
    expect(roboto, containsAll('AzĄłŻΩЖ²—…'.runes));
    expect(roboto, isNot(contains(0x2318)));
    final covered = {...roboto, ...symbols};

    final missing = <String>[];
    for (final file
        in Directory('lib')
            .listSync(recursive: true)
            .whereType<File>()
            .where((f) => f.path.endsWith('.dart'))) {
      final lines = file.readAsLinesSync();
      for (var i = 0; i < lines.length; i++) {
        for (final rune in lines[i].runes) {
          if (rune < 0x80 || covered.contains(rune)) continue;
          missing.add(
            '${file.path}:${i + 1}: U+${rune.toRadixString(16).toUpperCase()}',
          );
        }
      }
    }
    expect(missing, isEmpty);
  });
}
