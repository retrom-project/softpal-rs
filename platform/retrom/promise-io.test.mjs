import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import vm from 'node:vm';

function fixture() {
  const memory=new ArrayBuffer(4096), HEAPU8=new Uint8Array(memory), HEAPU32=new Uint32Array(memory), library={};
  const calls=[],stream={flags:0,position:7,seekable:true,stream_ops:{read:async(_,buffer,pointer,length,offset)=>{
    calls.push({offset,length});await Promise.resolve();for(let i=0;i<length;i++)buffer[pointer+i]=offset+i;return length;
  }}};
  const context=vm.createContext({LibraryManager:{library},mergeInto:Object.assign,HEAPU8,HEAPU32,FS:{ErrnoError:class extends Error {constructor(errno){super();this.errno=errno;}}},SYSCALLS:{getStreamFromFD:()=>stream}});
  vm.runInContext(readFileSync(new URL('./promise-io.js',import.meta.url),'utf8'),context);
  context.retromReadv=library.$retromReadv;
  HEAPU32.set([128,3,160,2],0);
  return {library,stream,calls,HEAPU8,HEAPU32};
}
test('WASI read awaits each native iovec and advances the shared file position by bytes, never a Promise',async()=>{
  const f=fixture();assert.equal(await f.library.fd_read(3,0,2,64),0);
  assert.equal(f.HEAPU32[16],5);assert.equal(f.stream.position,12);
  assert.deepEqual(f.calls,[{offset:7,length:3},{offset:10,length:2}]);
  assert.deepEqual([...f.HEAPU8.subarray(128,131)],[7,8,9]);
});
test('WASI positional reads await the reader without changing the descriptor offset',async()=>{
  const f=fixture();assert.equal(await f.library.fd_pread(3,0,2,20,64),0);
  assert.equal(f.stream.position,7);assert.equal(f.HEAPU32[16],5);assert.equal(f.calls[1].offset,23);
});
test('a failed content read remains a failure instead of a successful zero-byte read',async()=>{
  const f=fixture();f.stream.stream_ops.read=async()=>{throw new Error('CONTENT_READ_ABORTED');};
  await assert.rejects(()=>f.library.fd_read(3,0,2,64),/CONTENT_READ_ABORTED/);
});
