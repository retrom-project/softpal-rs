import test from "node:test";
import assert from "node:assert/strict";
import {createAsyncIoGuard} from "./io-guard.mjs";

test("createAsyncIoGuard isolates inputs during async readFile stalls and preserves pre-stall releases", async () => {
  let now = 100;
  const guard = createAsyncIoGuard(() => now);
  let resolveRead;
  const wrapped = guard.wrapReadFile(() => new Promise((resolve) => {
    resolveRead = resolve;
  }));

  // Pre-stall held Control key and mouse button 0.
  assert.equal(guard.allowKeyDown("Control"), true);
  assert.equal(guard.allowPointerDown(0), true);

  guard.beginStep();
  const pending = wrapped("data.pac", 0, 256);
  assert.equal(guard.isBusy(), true);

  // Stale moves, clicks, and new key presses during I/O suspension are dropped.
  assert.equal(guard.allowPointerMove(), false);
  assert.equal(guard.allowPointerDown(1), false);
  assert.equal(guard.allowKeyDown("Enter"), false);
  assert.equal(guard.allowKeyDown("Space"), false);

  // Releasing a key pressed before the stall is allowed through to avoid stuck skip keys.
  assert.equal(guard.allowKeyUp("Control"), true);
  // Releasing a key or button suppressed during the stall is dropped.
  assert.equal(guard.allowKeyUp("Enter"), false);
  assert.equal(guard.allowPointerUp(1), false);

  // Still holding Space from a suppressed keydown; its release after recovery is also dropped.
  now = 950;
  resolveRead(new Uint8Array(256));
  await pending;
  assert.equal(guard.isBusy(), false);
  assert.equal(guard.endStep(), 850);
  assert.equal(guard.totalStallMs(), 850);

  assert.equal(guard.allowKeyUp("Space"), false);
  // Pre-stall button 0 release still passes after recovery.
  assert.equal(guard.allowPointerUp(0), true);
  // Fresh post-stall click and key press pass normally.
  assert.equal(guard.allowPointerMove(), true);
  assert.equal(guard.allowPointerDown(0), true);
  assert.equal(guard.allowPointerUp(0), true);
  assert.equal(guard.allowKeyDown("Enter"), true);
  assert.equal(guard.allowKeyUp("Enter"), true);
});

test("createAsyncIoGuard keeps synchronous readFile hits non-blocking and recovers on rejections", async () => {
  let now = 50;
  const guard = createAsyncIoGuard(() => now);
  const syncRead = guard.wrapReadFile(() => new Uint8Array([1, 2, 3]));
  assert.deepEqual(syncRead("hot.dat", 0, 3), new Uint8Array([1, 2, 3]));
  assert.equal(guard.isBusy(), false);

  const failingRead = guard.wrapReadFile(async () => {
    now += 300;
    throw new Error("IO_FAIL");
  });
  await assert.rejects(() => failingRead("bad.dat", 0, 4), /IO_FAIL/);
  assert.equal(guard.isBusy(), false);
  assert.equal(guard.totalStallMs(), 300);
});
