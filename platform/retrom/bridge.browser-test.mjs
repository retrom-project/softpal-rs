export async function checkBridge(create) {
  const failures = [], canvas = document.createElement('canvas');
  let failExport = true, failEngine = false, saved = false, pointer = 8, game;
  const module = {
    HEAPU8: new Uint8Array(1024 * 1024), MEMFS: {},
    FS: {mkdirTree() {}, mount() {}, writeFile() {}, readdir: () => ['.', '..', 'save000.dat'],
      stat: () => ({mode: 0}), isDir: () => false,
      readFile() {if (failExport) throw new Error('SAVE_EXPORT_LIMIT'); return new Uint8Array([7]);}},
    _malloc: size => {const result = pointer; pointer += (size + 7) & ~7; return result;}, _free() {},
    _sena_host_set_sound_api: () => 1, _sena_host_set_scene_rendering() {},
    _sena_host_set_scene_gpu_crossfades() {}, _sena_host_scene_crossfade_count: () => 0,
    _sena_host_frame_width: () => 2, _sena_host_frame_height: () => 2,
    _sena_host_scene_texture_count: () => 0, _sena_host_scene_draw_count: () => 0,
    _sena_host_scene_clear_color: () => 0, _sena_host_audio_sink: () => 1,
    _sena_audio_render_i16() {}, _sena_audio_sink_destroy() {}, _sena_host_destroy() {},
    _sena_host_mouse_button() {},
    ccall(name) {
      if (name === 'sena_host_create') return 1;
      if (name === 'sena_host_step') {
        if (failEngine) throw new Error('TEST_ENGINE_FAULT');
        if (!saved) {saved = true; module.retromSave(0, 0, 0, new Uint8Array());}
      }
      return 0;
    },
  };
  globalThis.__softpalBridgeTestModule = module;
  const engineURL = URL.createObjectURL(new Blob([
    'export default async function(){return globalThis.__softpalBridgeTestModule;}',
  ], {type: 'text/javascript'}));
  const fontURL = URL.createObjectURL(new Blob([new Uint8Array([0])]));
  const check = (condition, message) => {if (!condition) throw new Error(message);};
  try {
    game = await create({canvas, files: [], identity: 'a'.repeat(64),
      engineURL, wasmURL: '', fontURL, readFile: () => {throw new Error('UNEXPECTED_READ');},
      onFailure: error => failures.push(String(error))});
    let rejected;
    try {await game.export();} catch (error) {rejected = String(error);}
    check(rejected?.includes('SAVE_EXPORT_LIMIT'), 'EXPORT_LIMIT_NOT_REPORTED');
    check(failures.length === 0, 'CHECKPOINT_FAILURE_TERMINATED_ENGINE');
    const before = game.frames();
    for (let i = 0; i < 40 && game.frames() === before; i++) await new Promise(r => setTimeout(r, 5));
    check(game.frames() > before, 'ENGINE_DID_NOT_CONTINUE_AFTER_EXPORT_FAILURE');
    failExport = false;
    const result = await game.export();
    check(result.snapshot.files[0].data === 'Bw==', 'EXPORT_RETRY_DID_NOT_RECOVER');
    game.acknowledge(result.revision);
    check(game.status().changed === false, 'RECOVERED_EXPORT_NOT_ACKNOWLEDGED');
    failEngine = true;
    for (let i = 0; i < 40 && !failures.length; i++) await new Promise(r => setTimeout(r, 5));
    check(failures.some(error => error.includes('TEST_ENGINE_FAULT')), 'ENGINE_FAILURE_NOT_REPORTED');
  } finally {
    await game?.close();
    URL.revokeObjectURL(engineURL); URL.revokeObjectURL(fontURL);
    delete globalThis.__softpalBridgeTestModule;
  }
}
