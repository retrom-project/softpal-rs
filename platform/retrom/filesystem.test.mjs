import {test} from 'node:test';
import assert from 'node:assert/strict';
import {runInNewContext} from 'node:vm';
import {readBounded, canonicalPath, mountGameTree, collectFiles, restoreFiles} from './filesystem.mjs';
import {createHash} from 'node:crypto';

test('reserved preprocessing directories are not mounted as base game files', () => {
  const mounted = [];
  const module = {Asyncify: {}, FS: {mkdirTree() {},
    createDataFile(directory, name) {mounted.push(directory + '/' + name);},
    lookupPath() {return {node: {stream_ops: {}}};},
  }};
  mountGameTree(module, ['data.pac', '.retrom/patches/a/data.pac', 'nested/.RETROM/launches/a.json']
    .map(path => ({path, sizeBytes: 1})), () => {throw new Error('unexpected read');}, () => false);
  assert.deepEqual(mounted, ['/game/data.pac']);
});

test('range reads remain bounded and preserve offsets across asynchronous short final chunks', async () => {
  const calls = [];
  const bytes = await readBounded(async (path, offset, length) => {
    calls.push({path, offset, length});
    return Uint8Array.from({length}, (_, i) => (offset + i) % 251);
  }, 'nested/data.dat', 123, 600000, () => false);
  assert.equal(bytes.length, 600000);
  assert.equal(calls.length, 3);
  assert.ok(calls.every(call => call.length <= 262144));
  assert.equal(bytes[599999], (123 + 599999) % 251);
});
test('truncated reads and cancellation cannot become successful filesystem reads', async () => {
  await assert.rejects(() => readBounded(async () => new Uint8Array(1), 'a', 0, 2, () => false), /LENGTH/);
  let cancelled = false, requests = 0;
  await assert.rejects(() => readBounded(async (_, __, length) => {
    requests++; cancelled = true; return new Uint8Array(length);
  }, 'a', 0, 600000, () => cancelled), /ABORT/);
  assert.equal(requests, 1);
});
test('source paths reject traversal, absolute paths and folded duplicates before mounting', () => {
  for (const path of ['../a', '/a', 'a/../b', 'a//b', 'a\\b', 'a\0b']) {
    assert.throws(() => canonicalPath(path), /PATH/);
  }
  assert.equal(canonicalPath('日本語/FILE.DAT'), '日本語/FILE.DAT');
});

test('host reads accept Uint8Array views from a different iframe realm', async () => {
  const foreign = runInNewContext('new Uint8Array([1, 2, 3])');
  assert.equal(foreign instanceof Uint8Array, false);
  const result = await readBounded(async () => foreign, 'game.dat', 0, 3, () => false);
  assert.deepEqual([...result], [1, 2, 3]);
});

function saveFilesystem(entries) {
  const files = new Map(entries);
  return {files, mkdirTree() {}, isDir: () => false,
    readdir: () => ['.', '..', ...files.keys()],
    stat: path => ({mode: 0, size: files.get(path.slice(7))?.length}),
    readFile: path => files.get(path.slice(7)),
    writeFile: (path, bytes) => files.set(path.slice(7), bytes),
  };
}

test('multiple native slots over 64 MiB export and restore within the 128 MiB checkpoint budget', () => {
  const bytes = new Uint8Array(17 * 1024 * 1024).fill(73);
  const source = saveFilesystem(Array.from({length: 4}, (_, i) => ['save00' + i + '.dat', bytes]));
  const snapshot = collectFiles(source, '/saves', 'content-identity', 'softpal-save-files');
  assert.equal(snapshot.files.length, 4);
  assert.ok(Buffer.byteLength(JSON.stringify(snapshot)) < 128 * 1024 * 1024);
  const restored = saveFilesystem([]);
  restoreFiles(restored, '/saves', snapshot, 'content-identity', 'softpal-save-files');
  assert.deepEqual([...restored.files.keys()], [...source.files.keys()]);
  const digest = createHash('sha256').update(bytes).digest('hex');
  for (const file of restored.files.values()) {
    assert.equal(file.length, bytes.length);
    assert.equal(createHash('sha256').update(file).digest('hex'), digest);
  }
});

test('restoration accepts multiple transmitted slots whose native bytes exceed 64 MiB', () => {
  const bytes = Buffer.alloc(17 * 1024 * 1024, 29);
  const data = bytes.toString('base64');
  const snapshot = {format: 'softpal-save-files', version: 1, scope: 'content-identity',
    files: Array.from({length: 4}, (_, i) => ({path: 'save00' + i + '.dat', data}))};
  const restored = saveFilesystem([]);
  restoreFiles(restored, '/saves', snapshot, 'content-identity', 'softpal-save-files');
  assert.equal(restored.files.size, 4);
  for (const file of restored.files.values()) assert.equal(Buffer.compare(bytes, file), 0);
});

test('the checkpoint budget includes base64 and JSON metadata on export and import', () => {
  const bytes = new Uint8Array(96 * 1024 * 1024);
  assert.throws(() => collectFiles(saveFilesystem([['save.dat', bytes]]), '/saves', 'identity', 'softpal-save-files'), /SAVE_EXPORT_LIMIT/);
  const restored = saveFilesystem([]);
  const snapshot = {format: 'softpal-save-files', version: 1, scope: 'identity',
    files: [{path: 'save.dat', data: 'A'.repeat(128 * 1024 * 1024)}]};
  assert.throws(() => restoreFiles(restored, '/saves', snapshot, 'identity', 'softpal-save-files'), /SAVE_RESTORE_LIMIT/);
  assert.equal(restored.files.size, 0);
});


test('only the selected overlay resources are mounted, with no manifests or neighboring patches', () => {
  const mounted = [];
  const module = {Asyncify: {}, FS: {mkdirTree() {},
    createDataFile(directory, name) {mounted.push(directory + '/' + name);},
    lookupPath() {return {node: {stream_ops: {}}};},
  }};
  const paths = ['data.pac', '.retrom/patches/chs/text.dat', '.retrom/patches/other/text.dat', '.retrom/launches/chs.json'];
  mountGameTree(module, paths.map(path => ({path, sizeBytes: 1})), () => {throw new Error('unexpected read');}, () => false,
    ['.retrom/patches/chs']);
  assert.deepEqual(mounted, ['/game/data.pac', '/game/.retrom/patches/chs/text.dat']);
});
