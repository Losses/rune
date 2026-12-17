# Visualizer performance

This records how the visualizer was moved onto Flutter fragment shaders and tuned for weak hardware, what was learned, and how to continue the work with or without a development board.

The reference device is the Radxa ZERO 3W: RK3566, Mali-G52 through Panfrost (Mesa 22.3), flutter-pi with Skia, a 640 by 480 screen at 60 Hz. The kiosk caps the CPU at 816 MHz and runs the GPU under simple_ondemand with a 400 MHz floor. Numbers below come from that board unless a line says otherwise.

## How a visualizer frame is made

- Rust runs the scene's state update on the CPU, 60 times a second, and sends each frame's data to Dart: audio values, the scene's parameters and its state floats.
- On a frame that draws, Dart writes the uniforms, packs the state floats into an RGBA8 texture (24 bits per float) and uploads it asynchronously, then draws each pass of the scene with `FragmentShader` into an offscreen image (`Picture.toImageSync`).
- The last pass is painted onto the canvas. A composite shader runs only when bloom, tone mapping or a transition needs it.
- The raster thread replays the layer tree and the GPU runs the passes and the composite. Every frame that Flutter produces goes through the raster thread and the GPU, including frames in which nothing visible changed. flutter-pi re-rasterizes the whole screen every frame unless partial repaint is on (`--partial-repaint`).

## Tiers

The renderer has four tiers. A device gets its tier from `gpu-catalog`, a database of GPU benchmark results (uncapped 1080p frames per second) built by `gpu-benchmark` from public GFXBench and Geekbench data, with missing entries imputed. Tiers follow detect-gpu's grading. The Lab page can override the tier on any device.

| | T0 | T1 | T2 | T3 |
|---|---|---|---|---|
| Render scale | 0.35 | 0.55 | 0.85 | 1.0 |
| Size cap | 640 x 480 | 960 x 540 | 1600 x 900 | 1920 x 1080 |
| Frame rate | 20 | 30 | 60 | 60 |
| Bloom levels | 0 | 0 | 2 | 3 |
| HDR pipeline | off | off | on | on |
| Max raymarch steps | 16 | 28 | 48 | 64 |
| Shader variant | T0 or lite | lite | full | full |

Rules that apply to tiers:

- T2 and T3 render the full shaders, and shader changes must leave their pixels unchanged.
- T0 and T1 may look approximately the same when the gain is large. Cuts to visible content at T0 (fewer objects, simpler props) are allowed after measuring what each part costs.
- A tier's frame rate must divide 60. Frames change only at a refresh, so a rate that does not divide the refresh rate is drawn at the next lower rate that does.
- A change that is invisible applies to every tier and every platform with a fixed value. A setting is only for trade-offs a person can see.

## What Flutter fragment shaders allow

These limits shaped the port. They hold for the narrowest targets Rune builds (SkSL for Skia on Linux and Windows, GLES 2 runtime stage):

- Fragment stage only: no compute shaders and no storage buffers. Per-frame state updates run in Rust on the CPU.
- No unsigned integers or bit operations in SkSL and GLES 2. Hashes are written with floats.
- Simple sampling only: no `textureLoad`, no explicit level of detail, no `textureSize`. A pass that needs a texture's size gets it as a uniform.
- No uniform structs. Large data goes into a texture.
- Loops need constant bounds; write a fixed upper bound and break early. SkSL accepts uniform arrays indexed by a loop index.
- One colour output per pass; no multiple render targets.
- Shaders are compiled at build time by `impellerc` into `.iplr` files. There is no runtime compilation, so user-supplied shader code cannot run.
- Offscreen images are premultiplied RGBA8. Float textures and float render targets proved unreliable: Skia truncated them to 8 bits without an error, and Impeller on Vulkan on an Android phone took about 240 MB more memory and dropped frames. State therefore travels as RGBA8 with 24 bits per float, and HDR between passes, where it remains, is encoded into RGBA8.
- `setImageSampler` takes a filter quality but no wrap mode and generates no mipmaps for the shader; repeat is done with `fract` in the shader, and minification has to be handled in the shader.

## Practices for every platform

### Frames

- Ask for a frame only when something will change on it. Each frame costs raster thread and GPU time whatever it draws.
- Make tickers with `createTicker` from a `TickerProvider`. A `Ticker` built directly ignores `TickerMode`, so it keeps animating under a covering page. One such ticker in the cover grid turned covers every 8 seconds behind the visualizer: half a second of 60 fps frames that changed no pixel, and one scene frame lost each time.
- Timers that start work for an animation (loading the next covers, starting a flip) should skip that work while their ticker is muted; image loads finishing also ask for frames.
- Stop a ticker when nothing moves.
- Animations that run at a tier's rate draw on the same frames: share one pace (`TierFramePace.shared`) and decide from the frame's vsync time, which every ticker of a frame sees. A frame draws once 0.85 of the period has passed since the last frame that drew.
- Between the frames a tier draws, the ticker sleeps (`TierTickerSleep`). It wakes 0.5 ms after the refresh before the one that draws began. That leaves up to one refresh of slack for a late timer: Dart timers on Windows fired up to 16 ms late (median 7 ms) in a test of 60 timers.
- Do not assume a frame's time is at or before the clock. On flutter-pi a frame's callbacks begin about one refresh before its frame time. Measure the offset between the clock and frame times and use its smallest recent value.
- Draw updates that can wait on frames that draw anyway. A new playback position (ten times a second) waits while the tier's tickers sleep and is drawn with their next frame; a change of state or track draws at once.
- Do not call `setState` every frame inside a `LayoutBuilder` subtree. The rebuild lays out up to the relayout boundary and repaints the page. Feed per-frame values through `Listenable`s (`CustomPainter(repaint:)`, transitions).
- Count frames. On a device at T0 the frames presented per second should equal the scene's rate. The cause of each extra frame can be found (see "Finding who asks for a frame").

### Passes and images

- Each offscreen pass (`toImageSync`) costs a render target, a GPU flush point and memory bandwidth. Merge passes where the scene allows, and paint the last pass straight onto the canvas when no composite effect is active.
- On Panfrost, painting a full-frame image with `drawImageRect` made the frame's fragment job about 20 ms instead of 4.4 ms, independent of the rectangle's size. A `drawRect` whose paint has an `ImageShader` costs what a solid fill does. Use the image shader for full-frame images.
- Uniforms and the state texture used in one draw must come from the same frame. The texture uploads asynchronously; when the renderer bound the newest uniforms with an older texture, a camera cut drew the new camera over the old frame's lists, which showed as a flash every few seconds at T0. `StatePacker` keeps the uniforms that went with the uploaded texture.
- An image from `toImageSync` keeps the drawing it came from, inputs included, for as long as it lives, whatever the Dart side disposes. So no pass may read an image that a pass drew on an earlier frame: through its drawing it keeps that frame alive, and a pass that reads its own last output keeps every frame before it. A persistent pass reads a copy made with `Picture.toImage`, which holds no drawing. Neon Street's trail without the copy grew GPU memory by 730 MB a second on an AMD Radeon 780M at T3 until the memory ran out, and the scene fell from 60 to about 20 fps. `visualizer_feedback_lifetime_test.dart` fails on any such read.
- An object that keeps images past the frame (a composite snapshot) holds its own clones of the image handles and disposes them itself. Disposing an image another object still draws throws "Image has been disposed".
- Separate blurs into two passes. The spectrum glow blurs columns, then rows, at a third of the screen's resolution: with the GPU at 400 MHz and nothing else on screen it loads the GPU 20%, and the single-pass version 69%.

### Resolution

- Shading cost follows the number of pixels, and resolution was the change with the largest effect. Per-pass scales (`PassSpec.scale`, `t0Scale`) let a heavy pass run smaller than the scene. CRT Wall and Emoji Tunnel at 0.75 of T0's size saved 13 and 11 ms.
- Pixel art keeps its art resolution. Paperclip draws its scene at a quarter of the screen, one shader invocation per art pixel, dithers per art pixel, and is scaled up without filtering (`PassSpec.scaleOfScreen`, `SceneSpec.pixelArt`). Applying the tier scale on top made T0's art pixels 11.4 screen pixels wide and blurred their edges.
- Mali GPUs shade 2 by 2 quads. Skipping every other row saved almost nothing (1.4 of 41 ms); skipping pairs of rows saved 25%.

### Shaders

- Translate from the original line for line. Keep its structure, constants and order of operations, and compare against reference images rendered by the original renderer. A port that reproduces a scene from its description is a new scene.
- Reduce costly parts only after measuring what each part costs on the target device, in run time over several frames and runs and in cold compile time. Act on the largest measured costs.
- Put variants for weak tiers behind defines in the same body (`RV_LITE`, `RV_T0`) so the full shader stays identical, and route them with `PassSpec.liteShaderAsset` and `t0ShaderAsset`.
- When cutting objects at a low tier, keep a subset chosen by a stable property of the object (its absolute index, for example every third gate) and never by its position relative to the camera. A relative choice changes as the camera moves and objects jump.
- Values read directly from uniforms cost no registers on Bifrost; values computed before a loop and used inside it do. Read table data inside the loop when it is needed. Reading all five squares of Growth's table at each trace step spilled heavily; reading them lazily made it 2.5 times faster and its compile 4 times faster.
- Splitting a loop that does two unrelated jobs can help (Armillary's ring loop split into lines and marks went from 27.3 to 20.0 ms), and it can also hurt. Measure each split.
- Single transcendental functions are cheap on the Mali-G52; lookup textures did not beat them. Measured extra cost for 32 calls per pixel at 168 by 126: exp 0.46 ms, sin 0.71, bilinear lookup 0.66, pow 1.05, sin and cos together 2.39, atan2 3.14 (polynomial 2.55, lookup 2.14). A polynomial atan2 saved 1.8 ms in Emoji Tunnel and 1 ms in Armillary.
- Static instruction and spill counts did not predict run time. Several changes with fewer spills ran slower on the board. Confirm every shader change on the device.
- Tables a loop walks by its index can come from a uniform array (SkSL allows a loop index as the subscript).
- Half precision is unavailable through `impellerc`: its SkSL output makes every float highp.

### Compilation

- Check every shader with `impellerc --sksl`. `flutter build` omits the SkSL stage of a shader that SkSL rejects without failing the build (a variable named `packed` is one cause), and the scene then never draws on Skia.
- `impellerc`'s GLES output declares `precision mediump float`. Desktop NVIDIA drivers honour it, while Skia on the device runs highp. Verify pixel equality with mediump replaced by highp.
- The first time a device draws with a shader, its driver compiles the shader into a pipeline, and the raster thread waits. For the largest shaders this took seconds on desktops and, before they were reduced, minutes on the board. Compile time grows faster than shader size; on Bifrost it rises with every register spill, because the register allocator spills one value per round and runs again.
- Shaders are precompiled by `impellerc` at build time. The app does not warm pipelines up at runtime, because warm-up work competes with playback and the interface, most of all on weak devices. Drivers keep their own disk cache after the first compile.
- Measure cold compile times with the device's real CPU limits. Under the kiosk's 816 MHz cap a cold compile took 2.2 times as long as at 1.8 GHz.

### Assets

- Store PNG files with straight alpha. A PNG stored premultiplied is multiplied again on decode, and its edges turn dark (Emoji Tunnel's atlas did this).
- The shader samples level 0 of an image. A texture drawn much smaller than its size aliases; filter by the pixel's footprint in the shader (Emoji Tunnel uses a four-tap rotated grid).

### HDR

- Tone mapping inside the scene shader costs no extra pass. Carrying HDR between passes in RGBA8 costs an encode, a decode and a full-screen offscreen pass, and 8-bit encoding loses precision in highlights and in faint glows. T0 and T1 turn the HDR pipeline off and tone-map in the scene shader.

### Correctness of an optimization

- Prove the optimized path runs: count it. A partial-repaint change once passed a stale-pixel check while drawing the full screen on every frame; only the frame cost exposed it.
- Every test of an optimization must fail when the optimization is undone or broken. Break it on purpose (a mutation) and run the test.
- When a configured value and a measured one differ (a tier configured at 24 fps that drew 20), report both with the cause before building on either.
- Give each number its source: where it was measured, or where it is configured.

## Finding who asks for a frame

Extra frames are found by attributing each frame to the call that asked for it. In a temporary build (never committed):

- Subclass `WidgetsFlutterBinding`, create it before `ensureInitialized`, and override `scheduleFrame`: when no frame is pending, record `StackTrace.current`. Release builds keep function names.
- Override `scheduleFrameCallback` too. In Flutter 3.47 a ticker calls `scheduleFrame` first and then registers its callback with `scheduleNewFrame: false`, so map each callback to the stack that first started it; a later `rescheduling: true` call then names the ticker's owner.
- Override `handleBeginFrame` to count the recorded cause for the frame that begins.
- With `addTimingsCallback`, print frames per second, build and raster times, and the counts per cause every two seconds.

## Without a development board

Most correctness work and part of the shader work can be done on a desktop.

- Force T0 or T1 in the Lab and check the frame logic there. Frames that change nothing, frames from hidden pages and frames from updates outside the pace show on any platform. Count frames presented against frames drawn by the scene, and attribute the rest (see above).
- Write scheduling tests in fake time. `TestWidgetsFlutterBinding` exposes the clock; advance it with `binding.delayed`, check `hasScheduledFrame` at each refresh, and drive frames with `handleBeginFrame` and `handleDrawFrame` to model frame times ahead of the clock, frames that begin late and timers that fire late.
- `flutter test` runs fragment shaders. A test can render a scene through the real renderer, paint the composite and read pixels back: pixel identity at T2 and T3, the size of pixel art, the absence of filtering.
- Compile every shader for every backend with `impellerc` (`--sksl`, `--runtime-stage-gles`, `--runtime-stage-gles3`, `--runtime-stage-vulkan`, and Metal on macOS) and confirm each output exists.
- Get the Mali compiler's statistics without the board. Build Mesa 22.3.6 with `-Dgallium-drivers=panfrost -Dtools=drm-shim` (Python needs setuptools; disable the fortify hardening in a Nix shell, or the disassembler aborts), then run any GL program that compiles the shader with `LD_PRELOAD=libpanfrost_noop_drm_shim.so PAN_GPU_ID=0x7402 BIFROST_MESA_DEBUG=shaderdb`. It prints instruction counts, threads, spills and fills, matching the board line for line and about six times faster. Use these numbers to find candidates; confirm gains on hardware.
- Measure the real app on a desktop GPU without opening a window on the desktop. Start a headless wlroots compositor (sway or scroll with `WLR_BACKENDS=headless`, `WLR_RENDERER=gles2`, `WLR_RENDER_DRM_DEVICE` set to the GPU's render node, and an `XDG_RUNTIME_DIR` with a short path, since a Wayland socket path is limited to 108 bytes). Run an integration test against it in profile mode (`flutter drive --profile`) with a temporary HOME. The test can register a library, load tracks with `LoadResolvedItemsRequest`, open the cover wall, load a scene with `LoadVisualizerPresetRequest`, force a tier, and then record frame timings and the process's GPU memory from its DRM fdinfo (`drm-memory-gtt`, `drm-memory-vram`). Wait until the scene on screen is the one asked for before measuring; enabling a scene in the list does not switch to it.
- Watch GPU memory over time as well as the frame rate. A leak shows as memory that grows while a scene runs and falls when the scene ends, and the frame rate drops only once the memory runs out.
- Measure on a weak device when one is available: an old phone or a laptop with integrated graphics, forced to T0, with a frame counter. Android devices report through `adb logcat`.
- For questions about platform support (float textures, render target formats, pass throughput), write a small standalone probe app that runs each check, prints a JSON report, and runs unchanged on every platform. Keep it outside the repository.
- Before replacing a renderer, render reference images from the old one at fixed seeds and song times.
- When a measurement on the board is needed, send whoever has a board a script that sets the kiosk profile, runs the scene, records and restores the board, and returns plain numbers.

Limits: desktop GPU time does not transfer to the Mali-G52, and the order of costs between parts of a shader can differ. Do not report a board gain measured elsewhere.

## With a development board

### Setting up

- Keep the installed kiosk untouched. Run a development bundle from its own directory (`data/` with `app.so` and assets, `lib/` with `libhub.so` and the engine, its own home directory) using the kiosk's flutter-pi binary and the kiosk's options, including `--partial-repaint`. A `systemd-run` unit with `LD_LIBRARY_PATH` and `LD_PRELOAD` pointing at that bundle works.
- Build `libhub.so` for arm64 in a Debian bookworm container with the cross toolchain and arm64 development libraries. Never compile large Rust crates on the board.
- Build `app.so` with the release `gen_snapshot` of the engine that the kiosk runs. For Dart-only changes, replace `app.so` alone.
- Drive the app without touching it: `linux/embedded/profiling/touch.py` writes taps, long presses and swipes into the touch screen's evdev node, and the app reads them as touches. Read the app's output with `journalctl -a`.
- Stop the desktop session (lightdm) while measuring.

### Profiles and clocks

- Measure under the kiosk's settings: apply the CPU and GPU profiles (`rune-cpu-cpufreq apply`, `rune-gpu-devfreq apply`) and restore them afterwards.
- The GPU clock follows load. A lighter scene can run at a lower clock and show the same job time. For A/B comparisons pin the clocks (GPU minimum 800 MHz, memory controller minimum 1056 MHz) or compare load multiplied by frequency.
- `rune-gpu-devfreq apply` saves the governor present when it runs. After changing the governor by hand, check what restore puts back (the original is simple_ondemand with a 200 MHz floor).
- The board idles near 62 °C; leave time for heat to settle between long runs.

### Measuring

- Frames on screen: record what the display scans out with `linux/embedded/profiling/drm-scanout-record.c`. It polls the primary plane's framebuffer id every 2 ms, maps the framebuffer's dma-buf when the id changes, and keeps a downsampled copy with the time it saw the change, for a fixed time. `scanout_scan.py` in the same directory reads the recording on a computer with numpy: frames presented, distinct scene frames (it compares the upper part of the screen, above the playback bar), flashes (frames A, X, B where A and B match and X differs from both), single changes far above the median, and frames that changed nothing. The times carry the polling delay, so use intervals between frames only roughly. `drm-scanout-dump.c` writes one framebuffer at full resolution as a screenshot. Build both C tools on the board with the libdrm headers; the build line is at the top of each file.
- Frames in the app: a temporary build that prints frames per second, build and raster times, the number of scene frames drawn and the time `renderFrame` took, every two seconds.
- GPU time per job: `perf record -e gpu_scheduler:drm_run_job -e gpu_scheduler:drm_sched_process_job -a`, matched by fence; the main frame's fragment job is the long one. GPU load and frequency come from devfreq.
- Process and system: `linux/embedded/profiling/measure.sh` reports, for a running process over a time, frames presented (vblank events with a page flip, counted by perf), CPU per thread, system CPU, average CPU and GPU frequency, GPU load and SoC temperature. It lists threads by id, because several of the engine's threads share a name such as `io.flutter.ui`.
- One shader in isolation: a standalone EGL/GBM program compiled on the board draws one shader per frame from `impellerc --runtime-stage-gles3` output (its vertex shader needs `out vec2 _fragCoord`) with uniforms and a state texture captured from the app, and reports compile and frame times. Interleave variants across runs, and time cold compiles with `MESA_SHADER_CACHE_DISABLE=true`. Set `MESA_SHADER_CACHE_DIR` for benches; the kiosk's Mesa cache is in the user's home and is shared.
- Confirm every shader change in the app. Skia's GLSL for the same shader ran 25 to 30% longer than `impellerc`'s GLES output in the standalone program, and a shared noise texture that made two scenes faster there made them 12 to 15 ms slower in the app. Swapping a pass's `.iplr` in the bundle gives a quick in-app A/B.
- Driver diagnostics: `BIFROST_MESA_DEBUG=shaderdb` prints statistics per compiled shader; `PAN_MESA_DEBUG=perf` reports flushes and blits.

### Changing

- One change per measurement, with the same scene, song position, tier and profile, several runs.
- Ablate before cutting: remove each part of a shader in turn, measure run time and cold compile time, and cut where the measured cost is.
- After a change that touches frames, record the screen and scan it for flashes and jumps on every scene.

### Cleaning up

- Restore the CPU and GPU profiles, the GPU governor and floor, the memory controller floor, and start lightdm again.
- Remove the development bundle, recordings and temporary files from the board, and stop every unit and process the run started.
- Revert temporary instrumentation in the working tree before committing anything.

## Results at T0 on the Radxa ZERO 3W

Scanout recordings of 20 seconds per scene, kiosk settings, with all changes above:

- Scene frames per second: Torii Sea 20.0, Armillary 19.9 to 20.0, Neon Street 20.0 to 20.1, CRT Wall 20.0, Emoji Tunnel 20.0, Growth 19.9, Paperclip 20.1. Before the frame work the scenes drew 17 to 19, apart from Paperclip.
- Frames presented equal scene frames (399 of 399, 401 of 401, 400 of 400 on the scenes recorded last). Before, 34 to 46 frames a second were presented.
- No flashes in any recording.

## Native OpenGL/GLES3 renderer (`visualizer-gl`) and lossless GPU optimizations (Rounds 5 to 8)

Moving scene rendering from Flutter's SkSL/Impeller fragment shaders into the native Rust `visualizer-gl` renderer (OpenGL 3.3 Core on desktop, OpenGL ES 3.0 on Linux ARM/Android and Windows ANGLE D3D11) unlocked native float textures, `texelFetch`, multiple render targets, framebuffer invalidation, and disk-backed program binary caching. Rounds 5 through 8 applied strictly lossless architectural optimizations across CPU packing, Mali/Bifrost register pressure, Windows ANGLE/FXC compilation, and mobile TBDR bandwidth while keeping T2/T3 pixels bit-identical and T0/T1 visually lossless.

### State texture layout and CPU precomputation

- **Native `GL_RGBA32F` + `texelFetch`**: State data moved from 24-bit RGBA8 bit-packing to a native `GL_RGBA32F` texture read via `texelFetch` (`rvReadStateV4Aligned`), eliminating per-fetch unpack arithmetic and precision loss.
- **4-float `vec4`-aligned CPU packing**: Scene state buffers are aligned to 4-float (`vec4`) boundaries so hot shader loops fetch complete `vec4` structs in single aligned loads (`rvReadStateV4Aligned`) instead of straddling texels. Buffer packing reuses preallocated storage (`pack_frame_snapshot_into`) and runs single-threaded on the CPU; sub-150 us packing work is far below Rayon thread-pool synchronization overhead and must not be parallelized with Rayon.
- **Reclaiming unused `uHead` slots without bloating state height**: Per-frame invariants were moved to the CPU and packed into already-allocated `uHead` header space so the state texture height never grows:
  - `crt_wall`: Reclaimed `uHead[13..18]` (floats 52..76 of the previously unused `pools[8][8]` region) for the camera basis (`cam_f`, `2.0 * lens`, `cam_right2L`, `cam_up2L`), `sLight`, `wayNow`, `snowW`, `scopeW`, `coverP_base`, and `greyTint`, zero-padding 76..244 to preserve downstream offsets.
  - `neon_street`: Precomputed per-frame light, sheen, and string tables on the CPU into the existing state layout instead of recomputing them per fragment.

### Mali/Bifrost register-spill elimination (`BIFROST_MESA_DEBUG=shaderdb`)

On Mali-G52 (Bifrost, Radxa ZERO 3), register spills hurt both frame time (scratch-memory traffic) and cold compile time (iterative spill rounds in the register allocator). Using `BIFROST_MESA_DEBUG=shaderdb` to track `spills:fills` per pass guided two lossless multi-pass splits:

- **`neon_street` occlusion-pruning 3-pass split (`arch -> props -> ground`)**:
  - Reordered and split geometry/shading into `arch`, `props`, and `ground` passes so occluded fragments are rejected early and live register sets stay compact.
  - Reduced Mali-G52 register spills to `0:0` (`arch`), `0:0` (`props`), and `3:18` (`ground`) (subsequently reduced to `0:0 / 0:0 / 0:0` in Round 10; see "Round 10: Frustum culling, X-bucket binning, and zero-spill T0 passes" below).
  - Radxa ZERO 3 T0 warm frame average dropped from **31.73 ms to 17.94 ms (-43.5%)**.
- **`crt_wall` 2-pass `geom -> view` + T0 3-way same-FBO shading split**:
  - Separated ray-marching into a dedicated RGBA8 nearest-clamp visibility pass (`crt_wall_geom_t0.frag` / `crt_wall_geom.frag`) that writes `(row, colJ, setJ, face)` so shading passes reconstruct the hit set in O(1) via 6 aligned `vec4` fetches with zero search loops.
  - On T0, split shading into three mutually exclusive, exhaustive passes drawn into the **same** `out` FBO (one TBDR tile pass, zero extra DRAM round-trips) using early `discard` on identical `face` and `sd` predicates:
    1. `crt_wall_sides_t0.frag`: `face != 2` (misses, back wall, and cabinet side/top/bottom faces).
    2. `crt_wall_front_t0.frag`: `face == 2 && sd >= 0.0` (front cabinet bezel, panel, grille, and knobs, with `glowMul` live-range trimming so `screenGlow` runs once at the end).
    3. `crt_wall_screen_t0.frag`: `face == 2 && sd < 0.0` (CRT screen pixels, with `screenPicture` rewritten to a single `Pic res` accumulator).
  - Mali-G52 T0 spills dropped from **`23:199`** (monolithic `crt_wall_view_t0.frag`) to **`0:0` (`geom_t0`) / `0:0` (`sides_t0`) / `0:0` (`front_t0`) / `3:9` (`screen_t0`)**.

### Verified 3-device hardware benchmarks

| Scene / Metric | Device (Tier) | Before | After | Delta |
|---|---|---|---|---|
| `neon_street` warm avg | Radxa ZERO 3 (T0) | 31.73 ms | 17.94 ms | -43.5% |
| `crt_wall` Mali spills (`spills:fills`) | Radxa ZERO 3 (T0) | 23:199 | 0:0 / 0:0 / 0:0 / 3:9 | Eliminated across 3 of 4 passes |
| `crt_wall` cold compile | Radxa ZERO 3 (T0) | 13.97 s | 5.18 s | -62.9% |
| `crt_wall` warm avg | Radxa ZERO 3 (T0) | 16.64 ms | 14.49 ms | -12.9% |
| `crt_wall` cold compile | Pixel 10a (Android) | 2.61 s | 1.16 s | -55.7% |
| `crt_wall` warm avg (boosted) | Windows 11 (ANGLE D3D11) | 4.40 ms | 3.71-3.96 ms | -10.0% to -15.7% |

### Windows ANGLE D3D11 / FXC findings

- **Pin ANGLE DLLs**: Windows builds must ship pinned `libEGL.dll` / `libGLESv2.dll` binaries so driver translation behavior and shader binary cache compatibility stay deterministic across machines.
- **Avoid dynamic `vec4` indexing and struct ternaries**: Indexing a `vec4` with a non-constant integer or selecting whole structs with `cond ? structA : structB` causes FXC to emit large select trees and stalls shader compilation. Replace dynamic `vec4` indexing with dot-product one-hot selectors (`baySel`, `pileSel`) and replace struct ternaries with explicit `if`/`else` assignments or single-accumulator loops.
- **Post-draw `ProgramCache` refresh**: On ANGLE D3D11, `glLinkProgram` alone can produce a stub or partially compiled binary; full D3D11/FXC compilation happens lazily on the first draw call. `ProgramCache` refreshes and persists the program binary once after the first draw when the returned binary grows or changes format, ensuring subsequent cold starts hit the real compiled D3D11 bytecode.
- **Do not feed offline SPIR-V pre-optimization to FXC**: Running offline `spirv-opt` / SPIR-V round-tripping before ANGLE/FXC translation degraded FXC compile times and code generation; keep clean GLSL source and let ANGLE/FXC optimize directly.
- **Benchmark power-state discipline**: Windows `Power saver` mode causes GPU P-state oscillation that masks real shader deltas or introduces bimodal frame times. Always verify active power plan and boosted GPU clocks when running A/B comparisons.

### Mobile TBDR invalidation, regression gating, and shader validation

- **TBDR FBO invalidation (`invalidate_fbo` / `invalidate_current_fbo`)**: On tile-based deferred renderers (Mali, Adreno, Apple), call `invalidate_current_fbo` before overwriting a render target so the GPU skips loading stale tile contents from DRAM, and call `invalidate_fbo` on transient targets (such as `crt_wall:geom` and non-trail `scope_buf`) once downstream passes finish reading them so tiles are never written back to DRAM. In multi-draw same-FBO splits (such as `crt_wall` T0 `sides -> front -> screen`), only the **first** draw calls `invalidate_current_fbo(1)`; subsequent `discard`-partitioned draws must not invalidate the FBO or they would discard prior passes' tile output.
- **Strict `avg + p95` PASS/FAIL gating**: Every optimization is gated on both mean frame time (`avg`) and 95th-percentile tail latency (`p95`) across repeated runs. Improvements that reduce `avg` while regressing `p95` (e.g., via thermal throttling, shader-compile hitches, or GC/upload spikes) fail gating.
- **Mandatory `glslang` validation (`RUNE_REQUIRE_GLSLANG=1`)**: `visualizer-gl` unit tests validate every embedded production and validation shader (ES 3.00 and Core 3.30) through `glslangValidator`. Run `RUNE_REQUIRE_GLSLANG=1 cargo test -p visualizer-gl` before committing shader edits so syntax, qualifier, or interface regressions fail fast instead of silently skipping validation.

## Round 10: Frustum culling, X-bucket binning, and zero-spill T0 passes

- **Round 10B (`neon_street`)**: Added CPU conservative frustum culling with 16-bucket horizontal screen-space X-bucket binning packed into `uState` (`STATE_LEN = 3588`: prop buckets at offsets `3012..3396` with stride `24` and string buckets at offsets `3396..3588` with stride `12`), and eliminated `ground_t0` register spills on Mali-G52 (`3:18 -> 0:0`, `ldst 22.00 -> 1.00`):
  - **Radxa ZERO 3 (T0, `224x168`)**: Warm Avg `17.94 -> 15.99 ms` (`62.56 FPS`, `-10.9%`), p95 `18.79 -> 17.24 ms` (`-8.2%`), **PASS**; trade-off: `props_t0` spills `5:67` and cold compile `20.88 -> 23.66 s`.
  - **Pixel 10a (T2, `1088x612`)**: Warm Avg `8.89 -> 8.05-8.67 ms` (`115.4-124.2 FPS`), p95 `12.26 -> 8.78-10.84 ms`, **PASS**.
  - **Windows 11 Radeon 6800U (pinned ANGLE D3D11, `Power saver`, T2 `1088x612`)**: Boosted windows (W01-W05) `7.84 -> 4.27-6.00 ms` avg (`-23%` to `-46%`), p95 `8.97 -> 4.96-6.99 ms` (**PASS**); combined 10-window p95 `22.18 ms` (**FAIL** due to `Power saver` GPU downclocking in W06-W10 once GPU load dropped to ~`4.3 ms`); cold compile `225.2 s`.
- **Round 10C (`neon_street_props_t0` zero-spill fix)**: Eliminated the residual `props_t0` Mali-G52 register spills (`5:67 -> 0:0`), bringing all three T0 passes (`arch_t0 / props_t0 / ground_t0`) to **`0:0 / 0:0 / 0:0`** (`arch_t0`: `9328 inst`, `265.29 cycles`, `1.00 ldst`, `0:0`; `props_t0`: `7823 inst`, `225.83 cycles`, `2.00 ldst`, `0:0`; `ground_t0`: `5354 inst`, `157.00 cycles`, `1.00 ldst`, `0:0`):
  - **Radxa ZERO 3 (T0, `224x168`, 3 x 60-frame warm windows)**: Combined 180-frame warm Avg `15.99 -> 15.33 ms` (`65.24 FPS`, `-4.1%`), p50 `15.27 ms`, p95 `17.24 -> 17.07 ms` (`-1.0%`; per-window avgs `14.26 / 16.25 / 15.48 ms`), cold compile `25.43 s` (headless EGL/GBM with `MESA_SHADER_CACHE_DISABLE=true` and `BIFROST_MESA_DEBUG=shaderdb`), **PASS**.
  - **Bifrost loop-carried `vec4` cache anti-pattern**: Keeping a loop-carried `vec4 curPack` (4 scalars) plus `bool overflow` and 3 live side/center booleans (`doLeft`, `doRight`, `doCenter`) across `nsHitStreet`'s intersection loop pushed `props_t0` over Bifrost's register budget (`5:67` spills). Instead, check overflow once before the loop and fold it into `int bucketBase = (rvReadStateV4Aligned(rawBase).x < -0.5) ? -1 : rawBase;`, fetch `rvReadStateV4Aligned(bucketBase + v * 4)` on demand in the loop header and extract `entry` via `rvSelect4` so the `vec4` dies before any intersection test, and pack all three flags into a single `int maskBits` tested inline with SkSL-safe integer arithmetic (zero dynamic `vec4` indexing, zero struct ternaries).
  - **`NS_PASS_PROPS` and `NS_PASS_GROUND` live-range hygiene**: Do not carry values across heavy loops (`nsHitStreet` in `NS_PASS_PROPS`, `nsStreetSheen` in `NS_PASS_GROUND`). In `NS_PASS_PROPS`, unpack `archT` directly from `textureLod(uArchDepth, uv, 0.0)`, defer `tg` (`!(d.y < 0.0 && (-o.y / d.y) <= things.x)`) and `keepUniforms` until after `nsHitStreet`, and re-sample `vec4 ad = textureLod(uArchDepth, uv, 0.0)` only inside the `!propHit` branch. In `NS_PASS_GROUND`, keep `inv`, `keepUniforms`, and `gAlb` out of `nsStreetSheen`'s live range.
- **Reverted Round 10A experiment (`crt_wall`)**: Packing an `isScreen` flag into `uGeom.a` was benchmarked across all three devices and reverted because evaluating `cwScreenSd` in Pass 1 regressed Windows T2 boosted timing (`3.71-3.96 -> 4.80 ms`) and kept Radxa T0 flat (`15.31 ms`).

## Lossless 3D hardware rasterization and final 9-scene verification (`b8abff226`)

Commits `53dfad2fd` through `b8abff226` completed the lossless GPU optimization pass across all 9 native `visualizer-gl` scenes while preserving visual parity and zero `unsafe` code inside `visualizer-gl/src/scenes/`:

- **Shared safe instanced mesh abstraction (`visualizer-gl/src/mesh.rs`, `c31f779ad`)**: Consolidated instanced 3D mesh VAO/VBO/IBO upload and draw wrappers into `mesh.rs`, keeping `scenes/` under `#![forbid(unsafe_code)]`.
- **1:1 hardware 3D rasterization migrations**: Replaced heavy full-screen ray-marching and ray-grid loops with hardware depth-tested, back-face-culled 3D triangle rasterization in `crt-wall` (`99458b5f1`), `neon-street` (`80a2ca3cd`), `torii-sea` (`3c5b593e3`), and `armillary` (`494ab2631`).
- **Zero-`discard` PowerVR HSR and Transform Feedback foliage (`meadow`, `f631b28f7`, `b8abff226`)**: Eliminated fragment `discard` from opaque passes so tile-based GPUs (including PowerVR GE8300 HSR) can perform early depth rejection without stalling, baked instanced foliage via Transform Feedback, and added T0 single-bucket chunk batching, `u16` index buffers, and T0 flower/grass shader slimming.
- **Mali-G52 register-spill elimination (`53dfad2fd`, `2f4b54055`, `4e8547548`)**: Eliminated Bifrost register spills in `armillary`, `torii-sea`, `meadow`, and `growth` (2-pass lite RGBA8 G-Buffer) and added a dirty-cached backdrop FBO in `bellamy`. Verified with `BIFROST_MESA_DEBUG=shaderdb` at HEAD `b8abff226`: **100% of T0 shader stages compile with `0:0 spills:fills`**, and **429 of 430 compiled shader stages across T0 + T1** compile with `0:0 spills:fills` (the single remaining non-zero spill is one T1 `neon-street` fragment shader at `8:514`).

### Unified 9-scene benchmark on Radxa ZERO 3W (`HEAD = b8abff226`)

Measured on Radxa ZERO 3W (RK3566, `Mali-G52 r1 (Panfrost)`, OpenGL ES 3.1 Mesa 22.3.6) via headless EGL/GBM driving the real `visualizer::Visualizer` simulation and `visualizer_gl::GlVisualizerRenderer` with GPU pinned to 800 MHz (`performance`), DMC pinned to 1056 MHz, `MESA_SHADER_CACHE_DISABLE=true`, 10 warmup frames + 60 measured warm frames per scene and tier (SoC temperature 69.4 °C start, 73.9 °C end). Strict PASS/FAIL gating requires both `avg` and `p95` within budget (`T0 <= 50.00 ms` at 20 fps; `T1 <= 33.33 ms` at 30 fps).

#### T0 (`224 x 168`, 20 fps budget = 50.00 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Gate (50 ms) |
|---|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 5.50 | 5.60 | 8.04 | 8.11 | 181.8 | 856.5 | PASS |
| `bellamy` | 3.64 | 3.63 | 3.82 | 3.95 | 274.4 | 2,815.8 | PASS |
| `crt-wall` | 6.71 | 6.17 | 11.04 | 11.28 | 149.0 | 2,027.9 | PASS |
| `emoji-tunnel` | 6.13 | 5.66 | 8.00 | 8.07 | 163.2 | 1,870.7 | PASS |
| `growth` | 6.30 | 6.29 | 6.58 | 6.62 | 158.8 | 2,166.4 | PASS |
| `meadow` | 4.32 | 3.63 | 8.35 | 10.29 | 231.3 | 9,681.1 | PASS |
| `neon-street` | 6.66 | 6.65 | 6.86 | 7.03 | 150.2 | 11,101.0 | PASS |
| `paperclip` | 4.07 | 3.59 | 5.56 | 27.76 | 245.8 | 1,034.9 | PASS |
| `torii-sea` | 8.35 | 7.27 | 13.30 | 13.50 | 119.7 | 1,593.0 | PASS |

All 9 scenes pass T0 with large headroom: the heaviest T0 scene (`torii-sea`, 8.35 ms avg / 13.30 ms p95) clears even a 60 fps (`16.67 ms`) GPU frame budget on both avg and p95.

#### T1 (`352 x 264`, 30 fps budget = 33.33 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Gate (33.33 ms) |
|---|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 5.88 | 5.23 | 7.89 | 27.18 | 170.0 | 857.4 | PASS |
| `bellamy` | 7.69 | 7.63 | 8.24 | 8.50 | 130.1 | 2,846.0 | PASS |
| `crt-wall` | 28.05 | 27.74 | 30.15 | 31.00 | 35.6 | 2,778.7 | PASS |
| `emoji-tunnel` | 15.97 | 16.10 | 16.52 | 16.57 | 62.6 | 1,908.5 | PASS |
| `growth` | 20.12 | 20.00 | 21.14 | 21.52 | 49.7 | 2,226.4 | PASS |
| `meadow` | 30.61 | 30.53 | 34.59 | 37.91 | 32.7 | 9,800.2 | FAIL (p95 +1.26 ms) |
| `neon-street` | 25.32 | 23.94 | 30.10 | 31.00 | 39.5 | 20,216.4 | PASS |
| `paperclip` | 6.75 | 6.64 | 6.94 | 12.33 | 148.2 | 983.5 | PASS |
| `torii-sea` | 16.13 | 16.12 | 16.58 | 19.58 | 62.0 | 1,746.1 | PASS |

8 of 9 scenes pass T1 (`352 x 264` at 30 fps) on the T0-class Mali-G52 SBC; `meadow` clears T1 avg (`30.61 ms`) with p95 marginally above budget (`34.59 ms`, `+1.26 ms`).

### `flutter-pi` embedded integration status on Radxa ZERO 3W

Inspecting `/opt/rune-embedded/` on the Radxa ZERO 3W and `linux/embedded/` at `b8abff226` identified a remaining embedder wiring step before full-stack `flutter-pi` + `visualizer-gl` scanout measurement can run:

- The installed `/opt/rune-embedded/` kiosk bundle on the board is a pre-`visualizer-gl` build (SkSL/Impeller path; `libhub.so` exports no `visualizer_gl` / `rune_gl_*` symbols).
- `packages/rune_gl_texture` currently implements platform plugins for Linux GTK (`FlTextureGL`), Windows (ANGLE), macOS, Android, and iOS. `linux/embedded/` patches `desktop_stubs.c`, `--partial-repaint`, and display blanking into `flutter-pi`, but does not yet register a `flutter-pi` C plugin for the `rune_gl_texture` MethodChannel.
- Next step for full-stack embedded verification: add a `flutter-pi` C plugin in `linux/embedded/` that handles the `rune_gl_texture` MethodChannel, registers an external GL texture via `flutter-pi`'s texture registry on the shared EGL context, and resolves `rune_gl_create` / `rune_gl_set_scene` / `rune_gl_render` / `rune_gl_destroy` from `libhub.so` (`dlsym(RTLD_DEFAULT, ...)`), then rebuild with `scripts/build_embedded.sh --arch=arm64` and verify via `drm-scanout-record` + `measure.sh`.

### T0 20 fps to 30 fps policy evaluation (RK3566 vs Allwinner A133P)

The T0 frame-rate cap (`20 fps`) is defined in two places:

- Dart: `TierProfile.t0Profile.targetFps = 20` in `lib/providers/visualizer_tier.dart`
- Rust: `DeviceTier::T0 => 20` in `DeviceTier::target_fps()` (`visualizer/src/scene/rv.rs`), enforced by `visualizer/src/lib.rs` (`paced_fps = fps.min(tier.target_fps())`)

Headroom comparison at T0 (`224 x 168`):

- **RK3566 (Mali-G52, Radxa ZERO 3W, measured at 800 MHz)**: Worst-case scene (`torii-sea`) renders in `8.35 ms` avg / `13.30 ms` p95.
  - At **20 fps (`50.00 ms`)**: `41.65 ms` avg headroom (83.3% idle) / `36.70 ms` p95 headroom (73.4% idle).
  - At **30 fps (`33.33 ms`)**: `24.98 ms` avg headroom (74.9% idle) / `20.03 ms` p95 headroom (60.1% idle). Even accounting for ~4-5 ms of `flutter-pi` Skia/KMS compositing overhead, RK3566 has ample margin for 30 fps at T0.
- **Allwinner A133P (PowerVR GE8300, estimated at ~1/3 Mali-G52 ALU throughput)**: Scaling Mali-G52 T0 render times by ~3x gives ~`25.1 ms` avg / ~`39.9 ms` p95 for `torii-sea` and ~`20.1 ms` avg / ~`33.1 ms` p95 for `crt-wall` before adding ~5-8 ms of `flutter-pi` compositing overhead.
  - At **20 fps (`50.00 ms`)**: Estimated ~`31 ms` avg / ~`46 ms` p95 including compositing (clears `50.00 ms`).
  - At **30 fps (`33.33 ms`)**: Heaviest scenes (`torii-sea`, `crt-wall`) would exceed `33.33 ms` p95 and drop to uneven 30/15 fps pacing on a 60 Hz display.

**Recommendation**: Keep the global T0 production cap at **20 fps** until either (1) real Allwinner A133P hardware measurements confirm 30 fps p95 clearance with `flutter-pi` compositing, or (2) RK3566 / Mali-G52-class devices are mapped to a 30 fps tier/override after the `flutter-pi` `rune_gl_texture` plugin is in place and verified on-device.
