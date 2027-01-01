// Retrom additions: MPL-2.0. Async on-demand I/O stall input isolation for softpal-host-v1.

export function createAsyncIoGuard(getRawNow = () => performance.now()) {
  let inFlight = 0;
  let stallStart = 0;
  let inStep = false;
  let stepStallMs = 0;
  let totalStallMs = 0;
  const pressedButtons = new Set();
  const suppressedButtons = new Set();
  const pressedKeys = new Set();
  const suppressedKeys = new Set();

  const rawNow = () => {
    const value = getRawNow();
    return Number.isFinite(value) ? value : 0;
  };

  const isBusy = () => inFlight > 0;

  const beginRead = (startedAt = rawNow()) => {
    if (inFlight === 0) stallStart = startedAt;
    inFlight += 1;
    let done = false;
    return () => {
      if (done) return;
      done = true;
      if (inFlight === 0) return;
      inFlight -= 1;
      if (inFlight === 0) {
        const delta = Math.max(0, rawNow() - stallStart);
        totalStallMs += delta;
        if (inStep) stepStallMs += delta;
      }
    };
  };

  const wrapReadFile = (readFile) => {
    if (typeof readFile !== "function") return readFile;
    return (...args) => {
      const startedAt = rawNow();
      const result = readFile(...args);
      if (result && typeof result.then === "function") {
        const finish = beginRead(startedAt);
        return Promise.resolve(result).finally(finish);
      }
      return result;
    };
  };

  const beginStep = () => {
    inStep = true;
    stepStallMs = 0;
  };

  const endStep = () => {
    inStep = false;
    const elapsed = stepStallMs;
    stepStallMs = 0;
    return elapsed;
  };

  return {
    isBusy,
    wrapReadFile,
    beginStep,
    endStep,
    totalStallMs: () => totalStallMs,
    allowPointerMove: () => !isBusy(),
    allowPointerDown(button) {
      if (isBusy()) {
        suppressedButtons.add(button);
        return false;
      }
      suppressedButtons.delete(button);
      pressedButtons.add(button);
      return true;
    },
    allowPointerUp(button) {
      if (suppressedButtons.delete(button)) return false;
      const wasPressed = pressedButtons.delete(button);
      if (isBusy()) return wasPressed;
      return true;
    },
    allowKeyDown(key) {
      if (isBusy()) {
        if (!pressedKeys.has(key)) suppressedKeys.add(key);
        return false;
      }
      suppressedKeys.delete(key);
      pressedKeys.add(key);
      return true;
    },
    allowKeyUp(key) {
      if (suppressedKeys.delete(key)) return false;
      const wasPressed = pressedKeys.delete(key);
      if (isBusy()) return wasPressed;
      return true;
    },
    reset() {
      pressedButtons.clear();
      suppressedButtons.clear();
      pressedKeys.clear();
      suppressedKeys.clear();
    },
  };
}
