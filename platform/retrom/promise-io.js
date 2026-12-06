// JSPI suspends Wasm at the WASI boundary. Synchronous MEMFS bookkeeping must
// not add a Promise to a byte count or to a descriptor's shared position.
mergeInto(LibraryManager.library, {
  $retromReadv__deps: ['$FS'],
  $retromReadv: async function(stream, iov, count, position) {
    if ((stream.flags & 3) === 1 || !stream.stream_ops.read) throw new FS.ErrnoError(8);
    if (!Number.isInteger(count) || count < 0 || count > 1024 || iov < 0 || iov + count * 8 > HEAPU8.length) {
      throw new FS.ErrnoError(28);
    }
    var positional = position !== undefined, total = 0;
    for (var index = 0; index < count; index++) {
      var pointer = HEAPU32[(iov >> 2) + index * 2], length = HEAPU32[(iov >> 2) + index * 2 + 1];
      if (pointer + length > HEAPU8.length) throw new FS.ErrnoError(21);
      var offset = positional ? position + total : stream.position;
      var read = await stream.stream_ops.read(stream, HEAPU8, pointer, length, offset);
      if (!Number.isSafeInteger(read) || read < 0 || read > length) throw new FS.ErrnoError(29);
      if (!positional) stream.position += read;
      total += read;
      if (read < length) break;
    }
    return total;
  },
  fd_read__deps: ['$FS', '$SYSCALLS', '$retromReadv'],
  fd_read__async: true,
  fd_read: async function(fd, iov, count, output) {
    try {
      var bytes = await retromReadv(SYSCALLS.getStreamFromFD(fd), iov, count);
      HEAPU32[output >> 2] = bytes;
      return 0;
    } catch (error) {
      if (error instanceof FS.ErrnoError) return error.errno;
      throw error;
    }
  },
  fd_pread__deps: ['$FS', '$SYSCALLS', '$retromReadv'],
  fd_pread__i53abi: true,
  fd_pread__async: true,
  fd_pread: async function(fd, iov, count, offset, output) {
    try {
      if (!Number.isSafeInteger(offset) || offset < 0) throw new FS.ErrnoError(28);
      var bytes = await retromReadv(SYSCALLS.getStreamFromFD(fd), iov, count, offset);
      HEAPU32[output >> 2] = bytes;
      return 0;
    } catch (error) {
      if (error instanceof FS.ErrnoError) return error.errno;
      throw error;
    }
  }
});
