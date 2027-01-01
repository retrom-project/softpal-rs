import {mountGameTree, restoreFiles, collectFiles} from './filesystem.mjs';
import {createAsyncIoGuard} from './io-guard.mjs';
import {createRenderer} from './renderer.mjs';

export const abi = 'softpal-host-v1';
export async function create(options) {
  const soundApi = {auto: 0, combined: 1, preloaded: 2}[options.soundApi ?? 'auto'];
  if (typeof soundApi !== 'number') throw new Error('SOFTPAL_SOUND_API_INVALID');
  const {canvas, files, readFile, restore, identity} = options;
  const {default: factory} = await import(options.engineURL);
  let stopped = false, paused = false, frames = 0, progress = restore ? 1 : 0, revision = 0, acknowledged = 0;
  let savedImage, handle = 0, sink = 0, timer = 0, rafId = 0, renderDue = true, pending = Promise.resolve(), lastFrame = performance.now();
  const scheduleRender = () => {
    if (stopped || paused || rafId || typeof requestAnimationFrame !== 'function') return;
    rafId = requestAnimationFrame(() => {
      rafId = 0;
      renderDue = true;
    });
  };
  const cancelRender = () => {
    if (rafId && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(rafId);
    rafId = 0;
  };
  const module = await factory({noInitialRun: true,
    locateFile: path => path.endsWith('.wasm') ? options.wasmURL : path,
    print: value => console.info('[softpal]', value), printErr: value => console.warn('[softpal]', value),
    onAbort: error => {if (!stopped) options.onFailure?.(new Error(String(error)));},
  });
  const image = (width, height, rgba) => {
    if (width < 1 || height < 1 || rgba.length !== width * height * 4) return undefined;
    const surface = document.createElement('canvas'); surface.width = width; surface.height = height;
    surface.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(rgba), width, height), 0, 0);
    return new Promise((resolve, reject) => surface.toBlob(blob => blob?.size ? resolve(blob) : reject(new Error('SCREENSHOT_FAILED')), 'image/png'));
  };
  module.retromSave = (slot, width, height, rgba) => {
    progress++; revision++;
    savedImage = image(width, height, rgba);
  };
  const ioGuard = createAsyncIoGuard(() => performance.now());
  const trackedReadFile = ioGuard.wrapReadFile(readFile);
  mountGameTree(module, files, trackedReadFile, () => stopped, options.overlayRoots ?? []);
  module.FS.mkdirTree('/game/save');
  module.FS.mount(module.MEMFS, {}, '/game/save');
  restoreFiles(module.FS, '/game/save', restore, identity, 'softpal-save-files');
  const fontResponse = await fetch(options.fontURL);
  if (!fontResponse.ok) throw new Error('SOFTPAL_FONT_LOAD_FAILED');
  module.FS.writeFile('/font.ttf', new Uint8Array(await fontResponse.arrayBuffer()));
  const overlayRoots = options.overlayRoots ?? [], patched = overlayRoots.length > 0 || !!options.overlayFontPath;
  const startTypes = ['string','string','string','number','number'];
  const startArgs = ['/game', options.textEncoding ?? 'sjis', options.language ?? 'jp', 1280, 720];
  if (patched) {startTypes.push('string','string'); startArgs.push(overlayRoots.join('\n'), options.overlayFontPath ?? '');}
  handle = await module.ccall(patched ? 'sena_host_create_with_overlays' : 'sena_host_create', 'number', startTypes, startArgs, {async: true});
  if (!handle) throw new Error('SOFTPAL_ENGINE_CREATE_FAILED');
  if (module._sena_host_set_sound_api(handle, soundApi) !== 1) {
    module._sena_host_destroy(handle);
    throw new Error('SOFTPAL_SOUND_API_INVALID');
  }
  if (options.textHook != null) {
    const hookBytes = options.textHook instanceof Uint8Array
      ? options.textHook
      : ArrayBuffer.isView(options.textHook)
        ? new Uint8Array(options.textHook.buffer, options.textHook.byteOffset, options.textHook.byteLength)
        : options.textHook instanceof ArrayBuffer
          ? new Uint8Array(options.textHook)
          : null;
    if (!hookBytes || !hookBytes.byteLength || typeof module._sena_host_set_text_hook !== 'function') {
      module._sena_host_destroy(handle);
      throw new Error('SOFTPAL_TEXT_HOOK_INVALID');
    }
    const hookPtr = module._malloc(hookBytes.byteLength);
    if (!hookPtr) {
      module._sena_host_destroy(handle);
      throw new Error('SOFTPAL_TEXT_HOOK_INVALID');
    }
    let hookOk = 0;
    try {
      module.HEAPU8.set(hookBytes, hookPtr);
      hookOk = module._sena_host_set_text_hook(handle, hookPtr, hookBytes.byteLength);
    } finally {
      module._free(hookPtr);
    }
    if (hookOk !== 1) {
      module._sena_host_destroy(handle);
      throw new Error('SOFTPAL_TEXT_HOOK_INVALID');
    }
  }
  module._sena_host_set_scene_rendering(handle,1);
  module._sena_host_set_scene_gpu_crossfades(handle,1);
  const renderer=createRenderer(module,canvas,options.onFailure);
  sink = module._sena_host_audio_sink(handle);
  const bgmSink = typeof module._sena_host_enable_bgm_sink === 'function' ? module._sena_host_enable_bgm_sink(handle) : 0;
  const audio = new AudioContext({sampleRate: 48000});
  const gain = audio.createGain(); gain.connect(audio.destination);
  const sfxBus = audio.createGain(); sfxBus.connect(gain);
  const bgmBus = audio.createGain(); bgmBus.connect(gain);
  let bgmTrack = audio.createGain(); bgmTrack.connect(bgmBus);
  const AUDIO_RATE = 48000, AUDIO_CHUNK_MAX = 4096, AUDIO_MIN_FILL = 256;
  const SFX_BASE_LEAD = 0.14, SFX_BURST_LEAD = 0.30, SFX_MAX_LEAD = 0.60, SFX_RECOVERY_LEAD = 0.03;
  const BGM_BASE_LEAD = 1.25, BGM_MAX_LEAD = 2.00, BGM_RECOVERY_LEAD = 0.03, BGM_FADE_S = 0.025;
  const AUDIO_BURST_HOLD_MS = 2500;
  const audioPtr = module._malloc(AUDIO_CHUNK_MAX * 2 * 2);
  const sfxSources = new Set(), bgmSources = new Set(), retiringSources = new Set();
  let sfxDeadline = 0, bgmDeadline = 0, audioBurstUntil = 0, lastBgmBusGain = -1;
  let lastBgmRev = bgmSink && typeof module._sena_host_bgm_revision === 'function' ? (module._sena_host_bgm_revision(handle) >>> 0) : 0;
  const flushBgmTrack = () => {
    if (!bgmSink) return;
    const now = audio.currentTime, oldTrack = bgmTrack, oldSources = [...bgmSources];
    bgmSources.clear();
    bgmTrack = audio.createGain(); bgmTrack.connect(bgmBus);
    if (audio.state === 'running' && oldSources.length > 0) {
      const fadeEnd = now + BGM_FADE_S;
      oldTrack.gain.setValueAtTime(oldTrack.gain.value, now);
      oldTrack.gain.linearRampToValueAtTime(0, fadeEnd);
      for (const source of oldSources) {
        retiringSources.add(source);
        source.onended = () => {retiringSources.delete(source); source.disconnect();};
        try {source.stop(fadeEnd + 0.005);} catch {}
      }
      setTimeout(() => {try {oldTrack.disconnect();} catch {}}, Math.ceil((BGM_FADE_S + 0.05) * 1000));
      bgmDeadline = fadeEnd;
    } else {
      for (const source of oldSources) {try {source.stop();} catch {} source.disconnect();}
      try {oldTrack.disconnect();} catch {}
      bgmDeadline = 0;
    }
  };
  const syncBgmBus = () => {
    if (!bgmSink) return;
    if (typeof module._sena_host_bgm_bus_gain === 'function') {
      const target = Math.min(1, Math.max(0, module._sena_host_bgm_bus_gain(handle)));
      if (Math.abs(target - lastBgmBusGain) > 1e-4) {
        if (lastBgmBusGain < 0 || audio.state !== 'running') bgmBus.gain.value = target;
        else bgmBus.gain.setTargetAtTime(target, audio.currentTime, 0.02);
        lastBgmBusGain = target;
      }
    }
    if (typeof module._sena_host_bgm_revision === 'function') {
      const rev = module._sena_host_bgm_revision(handle) >>> 0;
      if (rev !== lastBgmRev) {lastBgmRev = rev; flushBgmTrack();}
    }
  };
  const pumpBus = (busSink, targetNode, sources, deadline, targetLead, maxLead, recoveryLead, maxChunks, fallbackDtMs) => {
    if (!busSink) return 0;
    if (audio.state !== 'running') {
      if (fallbackDtMs > 0) {
        let remaining = Math.min(16384, Math.round(fallbackDtMs * (AUDIO_RATE / 1000)));
        while (remaining > 0) {
          const chunk = Math.min(AUDIO_CHUNK_MAX, remaining);
          module._sena_audio_render_i16(busSink, audioPtr, chunk);
          remaining -= chunk;
        }
      }
      return 0;
    }
    const now = audio.currentTime;
    if (deadline <= now || deadline > now + maxLead) deadline = now + recoveryLead;
    let needed = Math.round((now + targetLead - deadline) * AUDIO_RATE);
    if (needed < AUDIO_MIN_FILL) return deadline;
    let chunks = 0;
    while (needed > 0 && chunks < maxChunks) {
      const chunk = Math.min(AUDIO_CHUNK_MAX, needed);
      module._sena_audio_render_i16(busSink, audioPtr, chunk);
      const pcm = new Int16Array(module.HEAPU8.buffer, audioPtr, chunk * 2);
      const buffer = audio.createBuffer(2, chunk, AUDIO_RATE);
      const left = buffer.getChannelData(0), right = buffer.getChannelData(1);
      for (let i = 0; i < chunk; i++) {
        left[i] = pcm[i * 2] / 32768;
        right[i] = pcm[i * 2 + 1] / 32768;
      }
      const source = audio.createBufferSource(); source.buffer = buffer; source.connect(targetNode);
      sources.add(source); source.onended = () => {sources.delete(source); source.disconnect();};
      source.start(deadline);
      deadline += chunk / AUDIO_RATE;
      needed -= chunk;
      chunks++;
    }
    return deadline;
  };
  const pumpAudio = fallbackDtMs => {
    if (stopped || paused) return;
    syncBgmBus();
    const sfxLead = performance.now() < audioBurstUntil ? SFX_BURST_LEAD : SFX_BASE_LEAD;
    sfxDeadline = pumpBus(sink, sfxBus, sfxSources, sfxDeadline, sfxLead, SFX_MAX_LEAD, SFX_RECOVERY_LEAD, 8, fallbackDtMs);
    if (bgmSink) {
      const bgmChunks = audio.state === 'running' && bgmDeadline > audio.currentTime + 0.35 ? 4 : 8;
      bgmDeadline = pumpBus(bgmSink, bgmTrack, bgmSources, bgmDeadline, BGM_BASE_LEAD, BGM_MAX_LEAD, BGM_RECOVERY_LEAD, bgmChunks, fallbackDtMs);
    }
  };
  const enqueue = (action, fatal = true) => {const task = pending.then(action); pending = task.catch(error => {if (!stopped && fatal) options.onFailure?.(error);}); return task;};
  const listeners = [];
  const listen = (type, listener) => {canvas.addEventListener(type, listener); listeners.push([type, listener]);};
  const position = event => {
    const rect = canvas.getBoundingClientRect();
    return [(event.clientX - rect.left) * canvas.width / rect.width, (event.clientY - rect.top) * canvas.height / rect.height];
  };
  for (const type of ['pointermove','pointerdown','pointerup','pointercancel']) listen(type, event => {
    event.preventDefault();
    const button = event.button === 2 ? 1 : event.button === 1 ? 2 : 0;
    if (type === 'pointerdown') {
      canvas.focus();
      void audio.resume();
      if (!ioGuard.allowPointerDown(button)) return;
    } else if (type === 'pointermove') {
      if (!ioGuard.allowPointerMove()) return;
    } else if (!ioGuard.allowPointerUp(button)) {
      return;
    }
    const [x,y] = position(event);
    const busyMove = type !== 'pointermove' && ioGuard.isBusy();
    void enqueue(() => {
      if (!busyMove) module._sena_host_mouse_move(handle, x, y);
      if (type !== 'pointermove') module._sena_host_mouse_button(handle, button, type === 'pointerdown' ? 1 : 0);
    });
  });
  const keys = new Set();
  for (const type of ['keydown','keyup']) listen(type, event => {
    event.preventDefault();
    const down = type === 'keydown';
    if (down ? !ioGuard.allowKeyDown(event.key) : !ioGuard.allowKeyUp(event.key)) return;
    if (down) keys.add(event.key); else keys.delete(event.key);
    void enqueue(() => module.ccall('sena_host_key', null, ['number','string','number'], [handle,event.key,down ? 1 : 0]));
  });
  listen('contextmenu', event => event.preventDefault());
  const release = () => {
    ioGuard.reset();
    return enqueue(() => {
      for (const key of keys) module.ccall('sena_host_key', null, ['number','string','number'], [handle,key,0]);
      keys.clear(); for (let button = 0; button < 3; button++) module._sena_host_mouse_button(handle, button, 0);
    });
  };
  listen('blur', () => {void release();});
  const step = async () => {
    if (stopped || paused) return;
    const start = performance.now(), dt = Math.max(1, Math.min(100, Math.round(start - lastFrame))); lastFrame = start;
    try {
      const status = await enqueue(async () => {
        if (stopped || paused) return 0;
        if (audio.state === 'running') pumpAudio(0);
        const stepStart = performance.now();
        ioGuard.beginStep();
        let result = 0;
        let stallMs = 0;
        try {
          result = await module.ccall('sena_host_step', 'number', ['number','number'], [handle,dt], {async:true});
        } finally {
          stallMs = ioGuard.endStep();
        }
        if (stallMs > 0) {
          lastFrame = Math.min(performance.now(), lastFrame + stallMs);
        }
        if (performance.now() - stepStart > 45) audioBurstUntil = performance.now() + AUDIO_BURST_HOLD_MS;
        if (stopped) return result;
        pumpAudio(dt);
        const visible = typeof document === 'undefined' || document.visibilityState !== 'hidden';
        if (frames === 0 || (visible && (renderDue || typeof requestAnimationFrame !== 'function'))) {
          const width = module._sena_host_frame_width(handle), height = module._sena_host_frame_height(handle);
          renderer.render(handle, width, height);
          renderDue = false;
          scheduleRender();
          if (audio.state === 'running') pumpAudio(0);
        }
        return result;
      });
      if (stopped) return;
      frames++;
      if (status) {if (status === 1) options.onExit?.(); else throw new Error('SOFTPAL_ENGINE_FAULTED'); return;}
      timer = setTimeout(step, Math.max(0, 1000 / 60 - (performance.now() - start)));
    } catch (error) {if (!stopped) options.onFailure?.(error);}
  };
  await step();
  return {
    frames: () => frames,
    status: () => ({progress: progress > 0, revision: String(revision), changed: revision > acknowledged}),
    acknowledge: value => {acknowledged = Math.max(acknowledged, Number(value));},
    export: async () => enqueue(async () => {
      if (!progress) throw new Error('SOFTPAL_NO_SAVE');
      return {snapshot: collectFiles(module.FS, '/game/save', identity, 'softpal-save-files'), revision: String(revision),
        ...(savedImage ? {screenshot: await savedImage} : {screenshotUnchanged: true})};
    }, false),
    pause: async () => {paused = true; clearTimeout(timer); cancelRender(); await release(); await audio.suspend();},
    resume: async () => {if (stopped) return; paused = false; renderDue = true; lastFrame = performance.now(); void audio.resume(); void step();},
    volume: value => {gain.gain.value = Math.min(1, Math.max(0, value));},
    close: async () => {
      if (stopped) return; paused = true; clearTimeout(timer); cancelRender(); await release(); stopped = true; await pending;
      for (const [type, listener] of listeners) canvas.removeEventListener(type, listener);
      for (const set of [sfxSources, bgmSources, retiringSources]) {
        for (const source of set) {try {source.stop();} catch {} source.disconnect();}
        set.clear();
      }
      renderer.close();
      if (bgmSink) module._sena_audio_sink_destroy(bgmSink);
      module._sena_audio_sink_destroy(sink); module._sena_host_destroy(handle); module._free(audioPtr); await audio.close();
    },
  };
}
globalThis.retromSoftpal = {abi, create};
