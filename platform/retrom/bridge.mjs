import {mountGameTree, restoreFiles, collectFiles} from './filesystem.mjs';
import {createRenderer} from './renderer.mjs';

export const abi = 'softpal-host-v1';
export async function create(options) {
  const soundApi = {auto: 0, combined: 1, preloaded: 2}[options.soundApi ?? 'auto'];
  if (typeof soundApi !== 'number') throw new Error('SOFTPAL_SOUND_API_INVALID');
  const {canvas, files, readFile, restore, identity} = options;
  const {default: factory} = await import(options.engineURL);
  let stopped = false, paused = false, frames = 0, progress = restore ? 1 : 0, revision = 0, acknowledged = 0;
  let savedImage, handle = 0, sink = 0, timer = 0, pending = Promise.resolve(), lastFrame = performance.now();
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
  mountGameTree(module, files, readFile, () => stopped, options.overlayRoots ?? []);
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
  module._sena_host_set_scene_rendering(handle,1);
  module._sena_host_set_scene_gpu_crossfades(handle,1);
  const renderer=createRenderer(module,canvas,options.onFailure);
  sink = module._sena_host_audio_sink(handle);
  const audio = new AudioContext({sampleRate: 48000});
  const gain = audio.createGain(); gain.connect(audio.destination);
  const audioPtr = module._malloc(48000 * 2 * 2), activeSources = new Set();
  let audioDeadline = 0;
  const enqueue = (action, fatal = true) => {const task = pending.then(action); pending = task.catch(error => {if (!stopped && fatal) options.onFailure?.(error);}); return task;};
  const listeners = [];
  const listen = (type, listener) => {canvas.addEventListener(type, listener); listeners.push([type, listener]);};
  const position = event => {
    const rect = canvas.getBoundingClientRect();
    return [(event.clientX - rect.left) * canvas.width / rect.width, (event.clientY - rect.top) * canvas.height / rect.height];
  };
  for (const type of ['pointermove','pointerdown','pointerup','pointercancel']) listen(type, event => {
    event.preventDefault();
    if (type === 'pointerdown') {canvas.focus(); void audio.resume();}
    const [x,y] = position(event), button = event.button === 2 ? 1 : event.button === 1 ? 2 : 0;
    void enqueue(() => {
      module._sena_host_mouse_move(handle, x, y);
      if (type !== 'pointermove') module._sena_host_mouse_button(handle, button, type === 'pointerdown' ? 1 : 0);
    });
  });
  const keys = new Set();
  for (const type of ['keydown','keyup']) listen(type, event => {
    event.preventDefault();
    if (type === 'keydown') keys.add(event.key); else keys.delete(event.key);
    void enqueue(() => module.ccall('sena_host_key', null, ['number','string','number'], [handle,event.key,type === 'keydown' ? 1 : 0]));
  });
  listen('contextmenu', event => event.preventDefault());
  const release = () => enqueue(() => {
    for (const key of keys) module.ccall('sena_host_key', null, ['number','string','number'], [handle,key,0]);
    keys.clear(); for (let button = 0; button < 3; button++) module._sena_host_mouse_button(handle, button, 0);
  });
  listen('blur', () => {void release();});
  const step = async () => {
    if (stopped || paused) return;
    const start = performance.now(), dt = Math.max(1, Math.min(100, Math.round(start - lastFrame))); lastFrame = start;
    try {
      const status = await enqueue(() => module.ccall('sena_host_step', 'number', ['number','number'], [handle,dt], {async:true}));
      if (stopped) return;
      const width = module._sena_host_frame_width(handle), height = module._sena_host_frame_height(handle);
      renderer.render(handle,width,height);
      const sampleFrames = Math.min(48000, dt * 48);
      module._sena_audio_render_i16(sink, audioPtr, sampleFrames);
      if (audio.state === 'running') {
        const pcm = new Int16Array(module.HEAPU8.buffer, audioPtr, sampleFrames * 2);
        const buffer = audio.createBuffer(2, sampleFrames, 48000);
        for (let channel = 0; channel < 2; channel++) {
          const output = buffer.getChannelData(channel);
          for (let i = 0; i < sampleFrames; i++) output[i] = pcm[i * 2 + channel] / 32768;
        }
        if (audioDeadline < audio.currentTime || audioDeadline > audio.currentTime + 0.5) audioDeadline = audio.currentTime + 0.03;
        const source = audio.createBufferSource(); source.buffer = buffer; source.connect(gain);
        activeSources.add(source); source.onended = () => {activeSources.delete(source); source.disconnect();};
        source.start(audioDeadline); audioDeadline += sampleFrames / 48000;
      }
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
    pause: async () => {paused = true; clearTimeout(timer); await release(); await audio.suspend();},
    resume: async () => {if (stopped) return; paused = false; lastFrame = performance.now(); void audio.resume(); void step();},
    volume: value => {gain.gain.value = Math.min(1, Math.max(0, value));},
    close: async () => {
      if (stopped) return; paused = true; clearTimeout(timer); await release(); stopped = true; await pending;
      for (const [type, listener] of listeners) canvas.removeEventListener(type, listener);
      for (const source of activeSources) {source.stop(); source.disconnect();}
      renderer.close(); module._sena_audio_sink_destroy(sink); module._sena_host_destroy(handle); module._free(audioPtr); await audio.close();
    },
  };
}
globalThis.retromSoftpal = {abi, create};
