#!/usr/bin/env python3
"""Build and verify the same browser assets for PR checks and immutable tags."""
import argparse
import json
from pathlib import Path
import re
import subprocess

import build as builder

def verify(output):
    metadata = json.loads((output / 'rpg-runtime-release.json').read_text())
    expected = set(builder.FORK['releaseAssets'])
    if {path.name for path in output.iterdir()} != expected:
        raise ValueError('RELEASE_FILE_SET_INVALID')
    if metadata['schemaVersion'] != 1 or metadata['repository'] != builder.FORK['forkRepository'] or \
       metadata['adapterAbi'] != builder.FORK['adapterAbi'] or \
       not re.fullmatch(builder.FORK['releaseTagPattern'], metadata['tag']) or \
       not re.fullmatch('[0-9a-f]{40}', metadata['commit']):
        raise ValueError('RELEASE_IDENTITY_INVALID')
    if {row['filename'] for row in metadata['files']} != expected - {'rpg-runtime-release.json'}:
        raise ValueError('RELEASE_FILE_SET_INVALID')
    for row in metadata['files']:
        path = output / row['filename']
        if path.is_symlink() or not path.is_file() or path.stat().st_size != row['sizeBytes'] or builder.sha(path) != row['sha256']:
            raise ValueError('RELEASE_ASSET_MISMATCH:' + path.name)
    print('Verified browser release:', metadata['tag'])

def release(output, tag, check):
    if not re.fullmatch(builder.FORK['releaseTagPattern'], tag): raise ValueError('RELEASE_TAG_INVALID')
    commit = builder.git('rev-parse', 'HEAD')
    if not check:
        if builder.git('status', '--porcelain'): raise ValueError('RELEASE_SOURCE_DIRTY')
        if builder.git('cat-file', '-t', 'refs/tags/' + tag) != 'tag' or \
           builder.git('rev-parse', tag + '^{commit}') != commit:
            raise ValueError('RELEASE_TAG_COMMIT_MISMATCH')
        subprocess.run(['git', 'merge-base', '--is-ancestor', commit,
                        'origin/' + builder.FORK['defaultBranch']], cwd=builder.ROOT, check=True)
    if not output.is_absolute() or output.is_symlink(): raise ValueError('RELEASE_OUTPUT_INVALID')
    output.mkdir(exist_ok=True)
    if any(output.iterdir()): raise ValueError('RELEASE_OUTPUT_NOT_EMPTY')
    builder.build(output)
    candidate = json.loads((output / 'retrom-core-candidate.json').read_text())
    metadata = {'schemaVersion': 1, 'repository': builder.FORK['forkRepository'], 'tag': tag,
                'commit': commit, 'upstreams': builder.FORK['upstreams'], 'adapterAbi': builder.FORK['adapterAbi'],
                'sourceTreeSha256': candidate['sourceTreeSha256'], 'files': candidate['files'],
                'build': {'rust': '1.100.0', 'emscripten': '7.0.2', 'fontCommit': builder.FONT_COMMIT,
                          'fontSha256': builder.FONT_SHA}}
    (output / 'retrom-core-candidate.json').unlink()
    (output / 'rpg-runtime-release.json').write_text(json.dumps(metadata, sort_keys=True, indent=2) + '\n')
    verify(output)

if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('output', type=Path)
    parser.add_argument('tag', nargs='?')
    parser.add_argument('--check', action='store_true')
    parser.add_argument('--verify', action='store_true')
    args = parser.parse_args()
    if args.verify: verify(args.output)
    else: release(args.output, args.tag or '', args.check)
