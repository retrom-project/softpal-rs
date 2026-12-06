// The host owns content identity, authorization and persistent caching.
const blockBytes = 256 * 1024;
// Match the Provider's uncompressed checkpoint budget, including base64 and JSON.
const checkpointBytes = 128 * 1024 * 1024;
const utf8 = new TextEncoder();
const envelopeBytes = (format, identity) =>
  utf8.encode(JSON.stringify({format, version: 1, scope: identity, files: []})).length;
const fileBytes = (path, dataLength) =>
  utf8.encode(JSON.stringify({path, data: ""})).length + dataLength;

export function canonicalPath(path) {
  if (typeof path !== "string" || !path || path.length > 4096 || /[\\:\x00-\x1f]/u.test(path) ||
      path.split("/").some(part => !part || part === "." || part === "..")) {
    throw new Error("CONTENT_PATH_INVALID");
  }
  return path;
}

export async function readBounded(read, path, offset, length, stopped) {
  canonicalPath(path);
  if (!Number.isSafeInteger(offset) || offset < 0 || !Number.isSafeInteger(length) || length < 0) {
    throw new Error("CONTENT_RANGE_INVALID");
  }
  const out = new Uint8Array(length);
  for (let copied = 0; copied < length;) {
    if (stopped()) throw new Error("CONTENT_READ_ABORTED");
    const count = Math.min(blockBytes, length - copied);
    const bytes = await read(path, offset + copied, count);
    if (stopped()) throw new Error("CONTENT_READ_ABORTED");
    if (!ArrayBuffer.isView(bytes) || Object.prototype.toString.call(bytes) !== '[object Uint8Array]' ||
        bytes.byteLength !== count) throw new Error("CONTENT_READ_LENGTH_MISMATCH");
    out.set(bytes, copied);
    copied += count;
  }
  return out;
}

/** A read-only file tree whose pread operations suspend the native stack. */
export function mountGameTree(module, files, read, stopped, overlayRoots = []) {
  const {FS, Asyncify} = module;
  for (const root of overlayRoots) {
    canonicalPath(root);
    if (!root.startsWith(".retrom/patches/") || root.split("/").length !== 3) throw new Error("CONTENT_OVERLAY_INVALID");
  }
  const folded = new Set();
  for (const file of files) {
    canonicalPath(file.path);
    if (folded.has(file.path.toLowerCase()) || !Number.isSafeInteger(file.sizeBytes) || file.sizeBytes < 0) {
      throw new Error("CONTENT_INDEX_INVALID");
    }
    folded.add(file.path.toLowerCase());
  }
  FS.mkdirTree("/game");
  for (const file of files) {
    if (file.path.split("/").some(part => part.toLowerCase() === ".retrom") &&
        !overlayRoots.some(root => file.path.startsWith(root + "/"))) continue;
    const path = "/game/" + file.path;
    FS.mkdirTree(path.slice(0, path.lastIndexOf("/")));
    FS.createDataFile(path.slice(0, path.lastIndexOf("/")), path.slice(path.lastIndexOf("/") + 1),
      new Uint8Array(), true, false);
    const node = FS.lookupPath(path).node;
    node.usedBytes = file.sizeBytes;
    node.stream_ops = {
      ...node.stream_ops,
      read(stream, buffer, offset, length, position) {
        if (!Number.isSafeInteger(position) || position < 0) throw new FS.ErrnoError(28);
        const count = Math.min(length, Math.max(0, file.sizeBytes - position));
        if (count === 0) return 0;
        const heap = buffer.buffer === module.HEAPU8.buffer;
        return Asyncify.handleAsync(async () => {
          const bytes = await readBounded(read, file.path, position, count, stopped);
          (heap ? module.HEAPU8 : buffer).set(bytes, offset);
          return bytes.length;
        });
      },
      write() {throw new FS.ErrnoError(2);},
      mmap() {throw new FS.ErrnoError(43);},
    };
  }
}

export function restoreFiles(FS, root, snapshot, identity, format) {
  FS.mkdirTree(root);
  if (!snapshot) return;
  if (snapshot.format !== format || snapshot.version !== 1 || snapshot.scope !== identity || !Array.isArray(snapshot.files)) {
    throw new Error("SAVE_RESTORE_INVALID");
  }
  let size = envelopeBytes(format, identity);
  const paths = new Set();
  for (const file of snapshot.files) {
    canonicalPath(file.path);
    if (paths.has(file.path.toLowerCase()) || typeof file.data !== "string" ||
        /[^A-Za-z0-9+/=]/u.test(file.data)) throw new Error("SAVE_RESTORE_INVALID");
    size += fileBytes(file.path, file.data.length) + (paths.size ? 1 : 0);
    paths.add(file.path.toLowerCase());
    if (paths.size > 10000 || size > checkpointBytes) throw new Error("SAVE_RESTORE_LIMIT");
  }
  for (const file of snapshot.files) {
    const bytes = Uint8Array.from(atob(file.data), char => char.charCodeAt(0));
    const path = root + "/" + file.path;
    FS.mkdirTree(path.slice(0, path.lastIndexOf("/")));
    FS.writeFile(path, bytes);
  }
}

export function collectFiles(FS, root, identity, format) {
  const files = [];
  let size = envelopeBytes(format, identity);
  const visit = (directory, prefix) => {
    for (const name of FS.readdir(directory).filter(name => name !== "." && name !== "..").sort()) {
      const path = directory + "/" + name, logical = prefix + name;
      if (FS.isDir(FS.stat(path).mode)) {visit(path, logical + "/"); continue;}
      if (/\.(?:tmp|lock)$/u.test(name)) continue;
      const bytes = FS.readFile(path);
      const key = logical.toLowerCase();
      size += fileBytes(key, Math.ceil(bytes.length / 3) * 4) + (files.length ? 1 : 0);
      if (files.length >= 10000 || size > checkpointBytes) throw new Error("SAVE_EXPORT_LIMIT");
      let binary = "";
      for (let offset = 0; offset < bytes.length; offset += 8192) {
        binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
      }
      files.push({path: key, data: btoa(binary)});
    }
  };
  visit(root, "");
  files.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
  return {format, version: 1, scope: identity, files};
}
