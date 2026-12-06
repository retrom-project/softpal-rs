# Retrom Web integration

The base game mount excludes `.retrom/` preprocessing directories, including
case variants, so their files cannot participate in native resource discovery.

The browser build uses Emscripten with JavaScript Promise Integration (JSPI), requiring a browser with WebAssembly.Suspending support. The read-only game filesystem forwards bounded positional reads to the host Content I/O reader; caching, identity and cancellation remain host-owned. Native saves live in a separate in-memory directory and are exported to the host only after actual gameplay saves. No game content belongs in a candidate or Release.

Build with `.github/rpg-runtime/build-candidate.sh /absolute/empty/output`. Set `EMSDK`, `CARGO_HOME` and `RUSTUP_HOME` when using shared local toolchains. The builder pins Rust and Emscripten, bundles the bridge, and includes a deterministic source archive, license material and SHA-256 provenance. Candidate builds do not publish or modify a release lock.

The fork keeps `main` as an upstream mirror. `retrom-fork.json` declares the maintenance baseline and immutable `retrom-core-*` release naming. Pull requests validate the Web path; tags publish those same assets after browser smoke checks. Browser startup is a build gate and does not certify real-game compatibility, save restoration or product acceptance.

Rendering uses the native scene descriptors and WebGL2, retaining the native
texture generations, blending and raster stage. Minified sprites use four-tap
bilinear sampling inside the selected source cell. Alpha-blended texels are
interpolated in premultiplied alpha, so hidden RGB cannot tint silhouette edges;
RGB-only blend modes retain their independent channel semantics. Original-size
and ordinary enlarged sprites keep their existing sampling. The CPU scene
compositor uses the same minification rule for captures and progress thumbnails.
This is a portable presentation policy, not a claim of native Windows filter
parity, and changes neither the host ABI nor portable save format 17. Save
thumbnails rasterize the complete last presented scene on demand, before the
menu replaces its layers.
Named ANI execution supports checked wait, parallel position/scale/alpha/rotation
lanes and label loops; unsupported opcodes remain reported rather than guessed.
The inherited engine still has unverified PAL formats and native-save boundaries;
product acceptance is recorded independently for each tested game.

The legacy SE unload instruction consumes one lane argument, independently of
the stop instruction's fade argument. Both paths release the selected audio
handles without consuming a caller's saved stack values. This follows the
existing native `se_unload` evidence in `reverse/evidence/action-native.json`
and the one-argument runtime contract in `pal-script`.

The optional browser `soundApi` setting selects `auto`, `combined` or `preloaded`.
It applies before the first VM step through `sena_host_set_sound_api`; it is launch
configuration and is not overwritten by progress snapshots. Automatic selection
retains script-clock detection. Explicit selection changes only SE load/play
arity: combined uses two/five arguments, while preloaded uses three/three.
The preloaded play flags select looping with bit 0 and fade-in with bit 2; the
third argument is the fade duration, not a loop flag. Other native play flags
(including synchronous wait and panning) are not established by this change.

Native VM evidence for the preloaded convention is MAJOKOI.exe SHA-256
`0d751d84fb091159852abed3d86e90223c1f75d58bbc1ba3865940743ab92831`,
image base `0x400000`: pop helper `0x431490`, SE load `0x421280`
(resource, slot, source type), and SE play `0x4210D0` (slot, flags, fade ms).
The same build's sync begin `0x42C8B0` and release `0x42C7C0` measure each
release duration from the begin clock. Native execution polls the same
instruction; the portable scheduler advances the PC, so each distinct release
consumes its own duration once. These are Game.exe VM contracts, independent
of the native PAL DLL ABI. Runtime validation remains separate from the evidence.

Save labels use the script's font size, type, effect and both colors without
changing the active ADV font. Save titles also honor `save_set_text_rect`'s
width and height: formatting tags are removed, lines wrap within that region,
and overflow ends in an ellipsis. Date/time labels share the font settings;
they are not enlarged by a portable minimum size.

For the same MAJOKOI.exe identity above, the VM title renderer `0x41E360`
reads the 512-byte native title at offset 8 and calls formatter `0x426920`.
The rectangle setter `0x41E300` pops width then height. Font setters
`0x41F110`, `0x41F0D0`, `0x41F090` and `0x41F030` write the low 16 bits of
size/type/effect and both 32-bit colors. Draw setup `0x41CBD0` temporarily
applies those values; day/time rendering uses it too (`0x41E600`/`0x41E900`).
These VM contracts add no native PAL export or portable save-format revision.

Action targets preserve the native image namespaces. In the same executable,
`0x42F980` maps plain scene slots to index + 16, `0x01000000` references to the
reserved window bank, and `0x02000000` references to button group/index. An
absent reserved or button surface never falls through to a scene sprite.
Window reconstruction at `0x4255E0` identifies base 0, body 4, name 5 and
mode-1 body 6. The portable renderer keeps the base, body and active wait
indicator separate so window actions do not fade the background or add their
alpha deltas together on a composite surface. The existing single portable
wait indicator occupies the first icon lane; this does not establish complete
parity for the native engine's other icon surfaces.

Action snapshots retain these surfaces through stable window bindings and
rebind after the font system rebuilds them. These current development bindings
remain in the existing portable version; no new save generation is introduced.

The browser save-file bridge bounds the complete serialized snapshot at 128 MiB,
including base64 expansion and JSON metadata. Export and restore use the same
budget, rather than imposing a separate 64 MiB native-file limit. The Provider
also validates both the serialized and decoded totals. Checkpoint export errors
reject that save request without reporting a fatal engine failure; the command
queue remains usable for a later retry, while execution errors remain fatal.

Persistent progress stores scene descriptors and references to immutable game
images instead of embedding their decoded RGBA surfaces. A resource reference
is used only after its dimensions and complete pixels match the captured scene;
loading reopens that resource through the normal game filesystem and checks its
digest. Missing or changed content fails before replacing the running scene.
Modified canvases retain lossless PNG pixels, solid canvases retain their color,
and repeated surfaces share one record. Filter reset backups follow the same
rules. VM word banks preserve their exact lengths and values using zero runs
or dense words, rather than writing unused zero capacity. The current development
portable format remains version 17. Its original-layout title/thumbnail prefix
does not establish that the original engine can read the portable extension.

The WebGL host explicitly enables borrowed sprite crossfade descriptors through
`sena_host_set_scene_gpu_crossfades`. Other C scene consumers retain materialized
RGBA by default. Browser transitions accumulate the two premultiplied RGBA8
layers in a bounded framebuffer and unpremultiply before ordinary native
blending, including PAL's per-layer rounding and saturating addition. This
avoids allocating, blending and uploading a full transition surface every frame.
Raster effects outside that descriptor path retain the engine's software path;
native save thumbnails still use on-demand CPU scene rasterization. Owned browser
pixel tests cover shifted translucent layers, row orientation, revision updates,
framebuffer cleanup and ordinary drawing after a transition.

Game LOAD also reconciles the restored text record with the global read bitmap.
The outgoing menu's current-line flag cannot determine whether the restored line
may use read-only skip. This changes no persisted progress layout and does not
mark a previously unread record as read merely because it was loaded.

All four ADV text producers (`2:2`, `2:15`, `2:16`, `2:17`) refresh the parked
save context when they wait for a click. Ordinary and quick saves therefore
retain the current line's PC, text arguments, history and scene together, even
when a script switches between plain, timed and immediate text commands.
The portable format remains version 17.

Faded inline quick-save/load controls keep their logical visibility at draw
alpha zero, matching PAL hit testing and the other toolbar controls. Their
hover callback remains reachable after a parked ADV restore;
hiding the ADV window still removes its controls from hit testing.

The same MAJOKOI VM formatter at `0x411690` resolves `%t`/`%T` through its
TEXT.DAT record helper `0x431570` and `%f`/`%F` through its FILE.DAT slot helper
`0x431620`. Both accept dynamic strings. It consumes destination, format and
eight operands and returns 1. This is a VM formatting contract, separate from
font glyph validation and the PAL DLL ABI.

Recurring VM worker callbacks keep running while the main script waits for
input or a timer. Returning from the callback clears its in-flight invocation,
not its registration. Persistent progress retains the registration, suspended
continuation and remaining wait using compact word banks; raster waits use
stable scene/button references rather than arena handles. The unreleased
portable format stays at version 17.

Native evidence for this worker lifecycle is MAJOKOI.exe SHA-256
`0d751d84fb091159852abed3d86e90223c1f75d58bbc1ba3865940743ab92831`:
VM create `0x41CB10`, suspend `0x41CAA0`, exit `0x41CAD0`, frame pump
`0x42D370` / `0x41CA00`, and return-type-3 handling `0x41B4F0`.
These are Game.exe VM semantics, independent of PAL export declarations.

Canvas VM calls consume their complete native arguments: `sp_create` takes
slot, file string, position and canvas dimensions (six words); `sp_bitblt`
takes the destination rectangle, source position and copy lane (nine words).
A `#hex` source creates a color canvas; named images follow normal resource
loading. Copies replace RGBA pixels without changing geometry or visibility.
This fixes caller-stack leaks and prevents hover tooltips from leaving enlarged
background fragments. Native VM wrappers `0x416980` and `0x417030` in the same
MAJOKOI build delegate to `0x42ED30` and `0x414160`. The checked PAL copy
boundary is separately declared in `reverse/abi/pal32.json`; native out-of-range
memory accesses are bounded by the portable surface adapter.

## Explicit resource patches

The browser bridge accepts ordered `overlayRoots` and an optional game-relative
`overlayFontPath`. `sena_host_create_with_overlays` applies them before reading
ARCHIVE.DAT, SYSTEM.INI, startup DAT files or the script. Every active loose file
and declared search path precedes active PAC files, followed by the original
resource search. Unselected directories are never searched recursively. Original
PAC member keys keep Shift-JIS encoding when display text uses GBK or UTF-8.
Original runs reject `.retrom` resource references and ignore metadata paths.

The selected patch mount contains only its `.retrom/patches/<id>/` resources.
The runtime validates its version-1 launch manifest, files, sizes and SHA-256
before selection; manifests and other patches remain outside the game view.
Save scope is the content digest plus the selected overlay root; a foreign
scope fails before importing any native save files. Original scope remains the
content digest. Native save-directory writes stay in the separate writable save
mount. Language fields select authored multilingual data and do not supply
translation resources by themselves.

An explicit patch face is primary, with per-glyph fallback to the core CJK face.
TrueType face construction selects regular weight 400 when a `wght` variation
axis exists, including default, external and secondary fallback faces. Static
faces keep their original metrics and outlines. This leaves font bytes, native
text colors, coverage/outline kernels and portable save format 17 unchanged.
When that face is active, legacy bitmap glyphs cannot substitute untranslated
or remapped code-page glyphs. Static normalization may convert documented text
records without executing native patch loaders. Runtime-only binary hooks are
not implied by resource patch support and require separate evidence.

## Automatic ADV waits

An explicit `wait_click(-1)` following a text producer uses the live auto-mode
latch and the existing voice-gated timeout. Hidden-window and explicitly timed
UI waits retain their own input semantics. Auto-mode ADV waits also refresh the
current save context; ordinary and quick saves restore that visible line as a
manual wait and can continue normally. The portable save format stays at 17.

## Native title operand profiles

Category 15 index 2 has both a single-title wrapper and a two-operand wrapper.
The core follows a validated PE VM-dispatch instruction through category 15's
handler table and recognizes the single-pop wrapper and its linked VM-pop
helper. Unlinked bytes, data-section signatures and truncated images cannot
select that profile; unrecognized wrappers retain the two-operand default.
Neither game names, hashes nor scenario addresses select the calling contract.
Native programs are inspected as data and are never executed by this probe.

The selected arity preserves the caller's argument-frame marker through ADV
waits, ordinary/quick saves and scene returns. Portable checkpoint capture
remains adapter-owned even where the native wrapper only updates a debug
title. This changes neither the host ABI nor snapshot format 17. Acceptance
must write new saves with the corrected producer: a prior development save
which already lost a frame word is not repaired during restore.

## Bounded static audio decoding

Vorbis in Ogg and ordinary PCM in WAVE can supply an exact decoded frame count
through the existing container reader. Vorbis uses packet block durations read
from mode headers; the final granule can disagree with non-gapless PCM length
and cannot select allocation size by itself. Those sources decode directly into one
shared PCM allocation instead of decoding the complete track once to count it
and again to fill it. Rate and actual output length must match the declaration;
a mismatch discards the incomplete allocation and uses the measured-count path.
Other containers retain that path. Both paths reject zero output, arithmetic
overflow and more than 33,554,432 stereo frames (256 MiB of decoded frames).
PCM samples, native source-byte positions, loop regions and playback controls
keep their existing semantics. Browser acceptance must repeat a real scene
which loads a new track; startup or an already decoded track is insufficient
evidence for this performance change.
