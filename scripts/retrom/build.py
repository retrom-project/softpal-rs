#!/usr/bin/env python3
"""Build the browser ABI and its deterministic source/licensing materials."""
from __future__ import annotations
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
FORK = json.loads((ROOT / 'retrom-fork.json').read_text())
CORE = FORK['adapterAbi'].removesuffix('-host-v1')
FONT_COMMIT = 'a85815a42757630ce188fdad368c2dfc444d4773'
FONT_SHA = 'a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da'
FONT_LICENSE_SHA = '1c05c68c34f9708415aada51f17e1b0092d2cea709bf4a94cd38114f9e73d7d9'

def run(*args, **kwargs):
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True, **kwargs)

def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT).decode().strip()

def sha(path):
    h = hashlib.sha256()
    with Path(path).open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''): h.update(block)
    return h.hexdigest()

def rows():
    names = sorted(set(git('ls-files', '--cached', '--others', '--exclude-standard', '-z').split('\0')) - {''})
    return [{'path': n, 'mode': '100755' if (ROOT / n).stat().st_mode & 0o111 else '100644', 'sha256': sha(ROOT / n)}
            for n in names if (ROOT / n).is_file()]

def tree_digest(source):
    return hashlib.sha256(json.dumps(source, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()).hexdigest()

def fetch_verified(name, expected, url):
    target = ROOT / 'dist/inputs' / name
    target.parent.mkdir(parents=True, exist_ok=True)
    if not target.exists():
        with urllib.request.urlopen(url, timeout=60) as response: target.write_bytes(response.read())
    if sha(target) != expected: raise ValueError('BUILD_INPUT_HASH_MISMATCH:' + name)
    return target

def cargo(*args, env):
    command = ['cargo', *map(str, args), '--message-format=json']
    # rustc linker arguments follow `--`; put the message option before it.
    if '--' in command:
        command.remove('--message-format=json')
        command.insert(command.index('--'), '--message-format=json')
    process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True)
    manifests = set()
    for line in process.stdout:
        try: item = json.loads(line)
        except ValueError:
            print(line, end=''); continue
        if item.get('reason') == 'compiler-message':
            print(item['message'].get('rendered', ''), end='')
        if item.get('reason') == 'compiler-artifact' and '/registry/src/' in item.get('manifest_path', ''):
            manifests.add(Path(item['manifest_path']))
    if process.wait(): raise subprocess.CalledProcessError(process.returncode, command)
    return manifests

def dependency_sources(manifests, env):
    lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
    pins = {(p['name'], p['version']): p.get('checksum') for p in lock['package']}
    cache = Path(env.get('CARGO_HOME', str(Path.home() / '.cargo'))) / 'registry/cache'
    result = []
    for manifest in sorted(manifests):
        package = tomllib.loads(manifest.read_text())['package']
        name, version = package['name'], package['version']
        archives = list(cache.glob('*/' + name + '-' + version + '.crate'))
        expected = pins.get((name, version))
        if len(archives) != 1 or not expected or sha(archives[0]) != expected:
            raise ValueError('DEPENDENCY_SOURCE_IDENTITY_INVALID:' + name)
        result.append((name + '-' + version + '.crate', archives[0], expected))
    return sorted(result)

def source_archive(target, source, dependencies):
    prefix = 'retrom-build-inputs/'
    if any(row['path'].startswith(prefix) for row in source): raise ValueError('SOURCE_PATH_COLLISION')
    with target.open('wb') as raw, gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode='w', format=tarfile.PAX_FORMAT) as archive:
            def add(name, data, mode=0o644):
                info = tarfile.TarInfo(name)
                info.size = len(data); info.mode = mode
                info.uid = info.gid = info.mtime = 0
                info.uname = info.gname = ''
                archive.addfile(info, io.BytesIO(data))
            for row in source:
                add(row['path'], (ROOT / row['path']).read_bytes(), int(row['mode'][-3:], 8))
            for name, path, digest in dependencies:
                add(prefix + 'crates/' + name, path.read_bytes())
            add(prefix + 'cargo-sources.json', (json.dumps([
                {'archive': name, 'sha256': digest, 'sizeBytes': path.stat().st_size}
                for name, path, digest in dependencies], sort_keys=True, indent=2) + '\n').encode())

def environment():
    env = os.environ.copy()
    sdk = Path(env.get('EMSDK', ''))
    if not (sdk / 'upstream/emscripten/emcc').is_file():
        sdk = next((p / 'tools/emsdk-7.0.2-linux-x64' for p in ROOT.parents
                    if (p / 'tools/emsdk-7.0.2-linux-x64/upstream/emscripten/emcc').is_file()), None)
    if sdk is None: raise ValueError('EMSDK_7_0_2_REQUIRED')
    env['EMSDK'] = str(sdk)
    env['EM_CONFIG'] = str(sdk / '.emscripten')
    env['PATH'] = str(sdk / 'upstream/emscripten') + os.pathsep + env['PATH']
    rust_version = subprocess.check_output(['rustc', '--version'], cwd=ROOT, env=env, text=True).split()
    emcc_version = subprocess.check_output(['emcc', '--version'], cwd=ROOT, env=env, text=True).splitlines()[0]
    if rust_version[:2] != ['rustc', '1.100.0']: raise ValueError('RUST_1_100_0_REQUIRED')
    if ' 7.0.2 (' not in emcc_version: raise ValueError('EMSCRIPTEN_7_0_2_REQUIRED')
    env['CMAKE_TOOLCHAIN_FILE'] = str(sdk / 'upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake')
    cargo_home = Path(env.get('CARGO_HOME', str(Path.home() / '.cargo'))).resolve()
    env['RUSTFLAGS'] = '-C panic=abort --remap-path-prefix=' + str(ROOT) + '=. --remap-path-prefix=' + str(cargo_home) + '=/cargo'
    return env

def build(output):
    env = environment()
    run('npm', 'ci', '--prefix', 'platform/retrom')
    run('npm', 'test', '--prefix', 'platform/retrom')
    source = rows(); identity = tree_digest(source)
    flags = ['-O3', '-g2', '-sMODULARIZE=1', '-sEXPORT_ES6=1', '-sENVIRONMENT=web', '-sALLOW_MEMORY_GROWTH=1',
             '-sMAXIMUM_MEMORY=2147483648', '-sINITIAL_MEMORY=134217728', '-sSTACK_SIZE=16777216',
             '--js-library=' + str(ROOT / 'platform/retrom/promise-io.js'), '-sJSPI=1', '-sJSPI_EXPORTS=["main","sena_host_create","sena_host_create_with_overlays","sena_host_step"]', '-sCASE_INSENSITIVE_FS=1', '-sFORCE_FILESYSTEM=1',
             '-sEXPORTED_RUNTIME_METHODS=["FS","MEMFS","HEAPU8","ENV","Asyncify","ccall","UTF8ToString","stringToNewUTF8"]',
             '-sJSPI_IMPORTS=["fd_read","fd_pread"]']
    dependencies = cargo('build', '--locked', '--release', '--target', 'wasm32-unknown-emscripten', '-p', 'pal-vm',
        '--no-default-features', '--features', 'host-audio', '--lib', '-j', env.get('RETROM_BUILD_JOBS', '6'), env=env)
    exports = ['malloc','free','sena_host_create_with_overlays','sena_host_create','sena_host_step','sena_host_resize','sena_host_touch','sena_host_key',
               'sena_host_mouse_move','sena_host_mouse_button','sena_host_frame_rgba','sena_host_frame_width','sena_host_frame_height',
               'sena_host_destroy','sena_host_audio_sink','sena_audio_render_i16','sena_audio_sink_destroy',
               'sena_host_set_scene_rendering','sena_host_set_sound_api','sena_host_scene_texture_count','sena_host_scene_draw_count',
               'sena_host_scene_texture','sena_host_scene_draw','sena_host_scene_clear_color','sena_host_scene_rasterize']
    exports += ['sena_host_set_scene_gpu_crossfades', 'sena_host_scene_crossfade_count', 'sena_host_scene_crossfade',
                'sena_host_enable_bgm_sink', 'sena_host_bgm_revision', 'sena_host_bgm_bus_gain',
                'sena_host_set_text_hook']
    flags += ['-sEXPORTED_FUNCTIONS=' + json.dumps(['_' + name for name in exports], separators=(',', ':')),
              '--js-library=' + str(ROOT / 'platform/retrom/library.js'), '-sNO_EXIT_RUNTIME=1']
    native = ROOT / 'build/retrom/softpal-engine.mjs'
    native.parent.mkdir(parents=True, exist_ok=True)
    run('emcc', ROOT / 'target/wasm32-unknown-emscripten/release/libpal_vm.a', *flags, '-o', native, env=env)
    shutil.copyfile(native, output / (CORE + '-engine.mjs'))
    shutil.copyfile(native.with_suffix('.wasm'), output / (CORE + '.wasm'))
    run(ROOT / 'platform/retrom/node_modules/.bin/esbuild', 'platform/retrom/bridge.mjs', '--bundle', '--format=esm',
        '--target=es2022', '--legal-comments=inline', '--outfile=' + str(output / (CORE + '.mjs')))
    font = fetch_verified('font.ttf', FONT_SHA, 'https://raw.githubusercontent.com/google/fonts/' + FONT_COMMIT + '/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf')
    font_license = fetch_verified('FONT-OFL.txt', FONT_LICENSE_SHA, 'https://raw.githubusercontent.com/google/fonts/' + FONT_COMMIT + '/ofl/notosanssc/OFL.txt')
    shutil.copyfile(font, output / 'font.ttf'); shutil.copyfile(font_license, output / 'FONT-OFL.txt')
    license_path = ROOT / 'LICENSE-MPL-2.0'
    shutil.copyfile(license_path, output / 'LICENSE')
    sdk_license = Path(env['EMSDK']) / 'upstream/emscripten/LICENSE'
    (output / 'THIRD-PARTY-NOTICES.md').write_text((ROOT / 'THIRD-PARTY-NOTICES.md').read_text() + '\n## Emscripten license\n\n' + sdk_license.read_text())
    source_archive(output / (CORE + '-source.tar.gz'), source, dependency_sources(dependencies, env))
    if rows() != source: raise ValueError('SOURCE_CHANGED_DURING_BUILD')
    descriptor = {'schemaVersion':1, 'kind':'RETROM_CORE_CANDIDATE_V1','coreId':CORE,'repository':FORK['forkRepository'],
                  'branch':git('branch','--show-current'),'commit':git('rev-parse','HEAD'),'dirty':bool(git('status','--porcelain')),
                  'sourceTreeSha256':identity,'adapterAbi':FORK['adapterAbi'],
                  'files':[{'filename':p.name,'sizeBytes':p.stat().st_size,'sha256':sha(p)} for p in sorted(output.iterdir())]}
    (output / 'retrom-core-candidate.json').write_text(json.dumps(descriptor,sort_keys=True,indent=2)+'\n')

if __name__ == '__main__':
    output = Path(sys.argv[1])
    if not output.is_absolute() or not output.is_dir() or any(output.iterdir()): raise ValueError('ABSOLUTE_EMPTY_OUTPUT_REQUIRED')
    build(output)
