#!/usr/bin/env python3
"""Preserve the shipped upstream registry and generate reviewed fork supplements."""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
START = '// BEGIN RETROM ABI SUPPLEMENTS\n'
END = '// END RETROM ABI SUPPLEMENTS\n'

def generate(check):
    data = json.loads((ROOT / 'reverse/abi/pal32.json').read_text())
    registry = ROOT / 'crates/pal-vm/src/abi/generated.rs'
    original = registry.read_text().split(START)[0].rstrip() + '\n'
    body = START + '#[cfg(all(target_arch = "x86", target_os = "windows"))]\npub mod retrom_win32 {\n'
    for row in data['contracts']:
        body += '    pub type ' + row['name'] + ' = ' + row['rustType'] + ';\n'
    body += '}\npub const RETROM_ABI_CONTRACTS: &[AbiContract] = &[\n'
    for row in data['contracts']:
        body += '    AbiContract {\n'
        for key, field in [('name','name'),('prototype','prototype'),('implementation','implementation'),('notes','notes')]:
            body += '        ' + field + ': ' + json.dumps(row[key]) + ',\n'
        body += f"        stack_bytes: {row['stackBytes']},\n        evidence: &[\n"
        for evidence in row['evidence']:
            body += '            NativeBuildEvidence {build: ' + json.dumps(evidence['build']) + ', address: ' + hex(evidence['address']) + ', binary_sha256: ' + json.dumps(evidence['binarySha256']) + ', evidence: ' + json.dumps(evidence['evidence']) + '},\n'
        body += '        ],\n    },\n'
    body += '];\n' + END
    header = '/* Generated from pal32.json; supplements the retained upstream registry. */\n#pragma once\n#include <stdint.h>\n#if defined(_MSC_VER)\n#define RETROM_CDECL __cdecl\n#else\n#define RETROM_CDECL\n#endif\n'
    for row in data['contracts']:
        header += row['cDeclaration'] + '\n'
    for path, content in [(registry, original + '\n' + body), (ROOT / 'reverse/abi/pal32.h', header)]:
        if check:
            if not path.is_file() or path.read_text() != content: raise SystemExit('STALE_ABI: ' + str(path))
        else: path.write_text(content)

if __name__ == '__main__':
    parser = argparse.ArgumentParser(); parser.add_argument('--check', action='store_true')
    generate(parser.parse_args().check)
