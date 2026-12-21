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
| Render scale (internal GL) | 0.50 | 0.50 | 0.85 | 1.0 |
| Target texture cap | 1024 x 768 | 1920 x 1080 | 1600 x 900 | 1920 x 1080 |
| Frame rate | 30 (AB-frame) | 30 | 60 | 60 |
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

- Store PNG and WebP files with straight alpha (WebP: save with `exact`, or the encoder rewrites the colour under `a = 0`). An image stored premultiplied is multiplied again on decode, and its edges turn dark (Emoji Tunnel's atlas did this).
- Upload a mip chain with `TextureSampling::linear_mipmap_clamp(max_level)` and read it with `textureLod` by the pixel's footprint. A texture drawn much smaller than its size aliases at level 0. Emoji Tunnel's 256 px cells use `max_level = 3`, so no level mixes two cells.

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

## Lossless 3D hardware rasterization and final 9-scene verification (`da864c83c`)

Commits `53dfad2fd` through `da864c83c` completed the lossless GPU optimization pass across all 9 native `visualizer-gl` scenes while preserving visual parity and zero `unsafe` code inside `visualizer-gl/src/scenes/`:

- **Shared safe instanced mesh abstraction (`visualizer-gl/src/mesh.rs`, `c31f779ad`)**: Consolidated instanced 3D mesh VAO/VBO/IBO upload and draw wrappers into `mesh.rs`, keeping `scenes/` under `#![forbid(unsafe_code)]`.
- **1:1 hardware 3D rasterization migrations**: Replaced heavy full-screen ray-marching and ray-grid loops with hardware depth-tested, back-face-culled 3D triangle rasterization in `crt-wall` (`99458b5f1`, followed by pool/noise precomputation, SIMD cabinet state, and AA polyline scope in `1d8159b0f`), `neon-street` (`80a2ca3cd`, followed by the upper/shop facade pass split in `14d4cb2a4`), `torii-sea` (`3c5b593e3`, followed by sky/sea horizon splitting and sea mark culling in `2c6610cd3`), `armillary` (`494ab2631`), and `growth` (`de7af36cb`).
- **Zero-`discard` PowerVR HSR, Transform Feedback foliage, and T1 culling (`meadow`, `f631b28f7`, `b8abff226`, `da864c83c`)**: Eliminated fragment `discard` from opaque passes so tile-based GPUs (including PowerVR GE8300 HSR) can perform early depth rejection without stalling, baked instanced foliage via Transform Feedback, added T0 single-bucket chunk batching and `u16` index buffers, and in Round 3 (`da864c83c`) added T1 culling, TF compaction, and grass shading optimizations. On fixed snapshots on Radxa ZERO 3W (GPU 800 MHz, DMC 1056 MHz), Round 3 reduced `meadow` T1 from `41.76 ms` avg / `50.12 ms` p95 (`23.9 fps`) to `33.53 ms` avg (`-19.7%`) / `35.46 ms` p95 (`-29.3%`, `29.8 fps`), while keeping T0 flat at `9.31 ms` avg (`p95 10.24 -> 9.46 ms`, `-7.6%`).
- **100% Mali-G52 zero-spill shader suite (`53dfad2fd`..`da864c83c`)**: Eliminated Bifrost register spills across every scene, including the final T1 `neon-street` facade spill (`8:514 -> 0:0` via `14d4cb2a4`). Verified with `BIFROST_MESA_DEBUG=shaderdb` at HEAD `da864c83c`: **507 of 507 compiled shader stages across T0 (`250/250`) and T1 (`257/257`) compile with `0:0 spills:fills`**.

### Unified 9-scene benchmark on Radxa ZERO 3W (`HEAD = da864c83c`)

Measured on Radxa ZERO 3W (RK3566, `Mali-G52 r1 (Panfrost)`, OpenGL ES 3.1 Mesa 22.3.6) via headless EGL/GBM driving the real `visualizer::Visualizer` simulation and `visualizer_gl::GlVisualizerRenderer` with GPU pinned to 800 MHz (`performance`), DMC pinned to 1056 MHz, `MESA_SHADER_CACHE_DISABLE=true`, `BIFROST_MESA_DEBUG=shaderdb`, 10 warmup frames + 60 measured warm frames per scene and tier (SoC temperature 66.3 °C start, 72.2 °C end). Strict PASS/FAIL gating requires both `avg` and `p95` within budget (`T0 <= 50.00 ms` at 20 fps; `T1 <= 33.33 ms` at 30 fps).

#### T0 (`224 x 168`, 20 fps budget = 50.00 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (50 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 3.29 | 3.29 | 3.48 | 3.54 | 303.5 | 863.4 | 0 / 27 | PASS |
| `bellamy` | 3.60 | 3.60 | 3.71 | 4.04 | 277.7 | 2,806.5 | 0 / 9 | PASS |
| `crt-wall` | 6.30 | 6.28 | 6.59 | 6.99 | 158.7 | 1,543.6 | 0 / 22 | PASS |
| `emoji-tunnel` | 6.89 | 6.87 | 8.29 | 8.83 | 145.2 | 1,857.8 | 0 / 10 | PASS |
| `growth` | 6.41 | 6.41 | 6.53 | 6.60 | 156.0 | 823.1 | 0 / 19 | PASS |
| `meadow` | 4.32 | 4.32 | 4.44 | 4.53 | 231.7 | 9,780.0 | 0 / 87 | PASS |
| `neon-street` | 6.83 | 6.81 | 7.15 | 7.28 | 146.3 | 10,891.2 | 0 / 40 | PASS |
| `paperclip` | 3.20 | 3.20 | 3.30 | 3.39 | 312.7 | 976.6 | 0 / 9 | PASS |
| `torii-sea` | 7.06 | 7.04 | 7.23 | 8.47 | 141.7 | 1,383.0 | 0 / 27 | PASS |

All 9 scenes pass T0 with large headroom: the heaviest T0 scenes (`torii-sea`, 7.06 ms avg / 7.23 ms p95; `emoji-tunnel`, 6.89 ms avg / 8.29 ms p95) clear a 60 fps (`16.67 ms`) GPU frame budget by more than 2x on both avg and p95.

#### T1 (`352 x 264`, 30 fps budget = 33.33 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (33.33 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 5.09 | 5.06 | 5.59 | 5.69 | 196.4 | 851.6 | 0 / 27 | PASS |
| `bellamy` | 7.57 | 7.51 | 8.17 | 8.39 | 132.1 | 2,814.1 | 0 / 9 | PASS |
| `crt-wall` | 15.22 | 14.77 | 16.94 | 18.29 | 65.7 | 1,652.1 | 0 / 24 | PASS |
| `emoji-tunnel` | 20.00 | 20.35 | 24.16 | 24.39 | 50.0 | 1,863.9 | 0 / 9 | PASS |
| `growth` | 9.21 | 9.18 | 9.51 | 9.65 | 108.6 | 823.9 | 0 / 19 | PASS |
| `meadow` | 32.49 | 33.35 | 38.80 | 52.35 | 30.8 | 9,838.3 | 0 / 87 | FAIL (p95 +5.47 ms) |
| `neon-street` | 16.68 | 16.62 | 17.14 | 17.34 | 60.0 | 14,262.0 | 0 / 46 | PASS |
| `paperclip` | 6.50 | 6.48 | 6.69 | 6.82 | 153.8 | 972.7 | 0 / 9 | PASS |
| `torii-sea` | 15.45 | 15.25 | 17.22 | 18.75 | 64.7 | 1,460.6 | 0 / 27 | PASS |

8 of 9 scenes pass T1 (`352 x 264` at 30 fps) on the T0-class Mali-G52 SBC, with major Round 3 T1 wins in `crt-wall` (`28.05 -> 15.22 ms`), `growth` (`20.12 -> 9.21 ms`), and `neon-street` (`25.32 -> 16.68 ms`, eliminating the last remaining Bifrost spill). `meadow` clears T1 avg (`32.49 ms` steady-state, and `33.53 ms` avg / `35.46 ms` p95 on the fixed-snapshot R3E A/B vs `41.76 ms` / `50.12 ms` baseline) while p95 remains above the 33.33 ms T1 budget on Mali-G52 (and dense random seeds or mid-run chunk streaming can spike higher).

## Native 1.0x scaling restoration and unified 9-scene verification (`HEAD = d26d82086`)

After removing secondary per-scene resolution scaling in `da2072437` (restoring native `1.0x` tier resolution on `armillary`, `growth`, `torii-sea`, `neon-street`, and `crt-wall`), a follow-up batch of architectural and T0/T1 optimizations landed across the renderer:

- `neon-street`: Lossless wet-ground and MRT depth optimization (`426c4142c`) plus visual-preserving T0/T1 ground LOD (`d3a2985a0`).
- `torii-sea`: Hardware sea mesh and precomputed pillar table (`d727252a8`).
- `emoji-tunnel`: Tier-specialized shaders and mipmapped atlas (`482d887cb`).
- `growth`: T0/T1 volumetric dust LOD and early-outs (`f571d0641`).
- `crt-wall`: Glare, ghosting, RG8 noise, and idle scope pass optimizations (`7f42ce393`).
- `meadow`: Dedicated T1 LOD budget and lite render path (`d26d82086`).

### Unified 9-scene benchmark on Radxa ZERO 3W (`HEAD = d26d82086`)

Measured on Radxa ZERO 3W (RK3566, `Mali-G52 r1 (Panfrost)`, OpenGL ES 3.1 Mesa 22.3.6) via headless EGL/GBM driving the real `visualizer::Visualizer` simulation and `visualizer_gl::GlVisualizerRenderer` (`aarch64-unknown-linux-gnu` `visualizer-bench`, `patchelf --set-interpreter /lib/ld-linux-aarch64.so.1`) with GPU pinned to 800 MHz (`performance`), DMC pinned to 1056 MHz (`performance`), `MESA_SHADER_CACHE_DISABLE=true`, `BIFROST_MESA_DEBUG=shaderdb`, 10 warmup frames + 60 measured warm frames per scene and tier, silent (SoC temperature 65.6 °C start, 73.3 °C end). Verified **392 of 392 compiled Bifrost shader stages across T0 (`184/184`) and T1 (`208/208`) compile with `0:0 spills:fills`**. Strict PASS/FAIL gating requires both `avg` and `p95` within budget (`T0 <= 50.00 ms` at 20 fps; `T1 <= 33.33 ms` at 30 fps).

#### T0 (`224 x 168`, native `1.0x`, 20 fps budget = 50.00 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (50 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 3.89 | 3.89 | 4.00 | 4.14 | 257.2 | 1,079.9 | 0 / 24 | PASS |
| `bellamy` | 3.50 | 3.48 | 3.78 | 3.81 | 285.6 | 3,080.4 | 0 / 9 | PASS |
| `crt-wall` | 8.13 | 8.13 | 8.35 | 8.50 | 123.0 | 1,505.3 | 0 / 21 | PASS |
| `emoji-tunnel` | 4.04 | 4.01 | 4.24 | 4.49 | 247.7 | 1,699.6 | 0 / 10 | PASS |
| `growth` | 7.24 | 7.25 | 7.37 | 7.42 | 138.1 | 888.2 | 0 / 18 | PASS |
| `meadow` | 5.10 | 3.78 | 12.93 | 16.41 | 195.9 | 2,480.4 | 0 / 30 | PASS |
| `neon-street` | 9.08 | 9.10 | 9.23 | 9.39 | 110.1 | 10,089.8 | 0 / 39 | PASS |
| `paperclip` | 3.05 | 3.03 | 3.28 | 3.36 | 327.4 | 1,208.5 | 0 / 9 | PASS |
| `torii-sea` | 8.37 | 8.34 | 8.63 | 8.68 | 119.5 | 1,201.7 | 0 / 24 | PASS |

All 9 scenes pass T0 at full native `1.0x` tier resolution: the heaviest T0 scene (`neon-street`, 9.08 ms avg / 9.23 ms p95; `meadow` p95 12.93 ms during chunk updates) remains well under a 60 fps (`16.67 ms`) GPU frame budget, while `emoji-tunnel` dropped from `6.89 -> 4.04 ms` avg (`-41.4%`) and `meadow` T0 cold compile dropped from `9,780.0 -> 2,480.4 ms` (`-74.6%`).

#### T1 (`352 x 264`, native `1.0x`, 30 fps budget = 33.33 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (33.33 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 6.23 | 6.20 | 6.41 | 6.57 | 160.4 | 1,081.4 | 0 / 24 | PASS |
| `bellamy` | 7.49 | 7.48 | 7.66 | 7.68 | 133.5 | 3,101.9 | 0 / 9 | PASS |
| `crt-wall` | 15.49 | 14.89 | 17.61 | 18.20 | 64.6 | 1,590.7 | 0 / 24 | PASS |
| `emoji-tunnel` | 14.65 | 14.54 | 15.42 | 15.58 | 68.3 | 1,846.1 | 0 / 10 | PASS |
| `growth` | 11.70 | 11.70 | 11.82 | 11.83 | 85.5 | 939.8 | 0 / 18 | PASS |
| `meadow` | 15.34 | 15.01 | 18.20 | 22.13 | 65.2 | 4,301.5 | 0 / 45 | PASS |
| `neon-street` | 23.93 | 23.28 | 25.73 | 27.05 | 41.8 | 13,555.9 | 0 / 45 | PASS |
| `paperclip` | 6.42 | 6.40 | 6.64 | 6.74 | 155.8 | 1,280.3 | 0 / 9 | PASS |
| `torii-sea` | 16.86 | 16.62 | 18.84 | 20.22 | 59.3 | 1,187.7 | 0 / 24 | PASS |

All **9 of 9 scenes now pass T1 (`352 x 264` at 30 fps)** on the Mali-G52 SBC at native `1.0x` tier resolution (up from 8/9 at `da864c83c`). `meadow` dropped from `32.49 ms` avg / `38.80 ms` p95 (FAIL) to `15.34 ms` avg (`-52.8%`) / `18.20 ms` p95 (`-53.1%`, `65.2 fps`, PASS) with cold compile time cut from `9,838.3 -> 4,301.5 ms` (`-56.3%`). `emoji-tunnel` improved from `20.00 -> 14.65 ms` avg (`-26.8%`) and `24.16 -> 15.42 ms` p95 (`-36.2%`). Even with secondary downscaling removed (`da2072437`), `neon-street` (`23.93 ms` avg / `25.73 ms` p95) and all four other restored scenes clear the 33.33 ms T1 budget with margin.

## Hardware 3D rasterization of `emoji-tunnel`, `neon-street` facade split, and unified 9-scene verification (`HEAD = fc6e6e3db`)

Four native `visualizer-gl` optimizations landed after `d26d82086`:

- **`neon-street` (`1f7317822`)**: Fused grade-ink into pass 0, hoisted overhead wires and distant city silhouettes, and tuned T0/T1 fragment shaders.
- **`emoji-tunnel` (`7625d901a`)**: Migrated the full scene from per-pixel ray-marching/object loops to a 2-attachment `RGBA16F + RGBA16F + DEPTH24` MRT hardware 3D rasterization pipeline (`badge` hex prisms and `flake` boxes opaque-first with Early-Z, infinite `backdrop` at `z_ndc = 1.0`, far-fogged solids, 3D extruded `emoji` OBBs, additive `spark`/`light` billboards, and fullscreen `resolve` / `resolve_lite`). Side-by-side x86_64 visual parity verified T2 RMSE `1.29-1.79`.
- **`emoji-tunnel` T0 native `1.0x` (`86fb8d592`)**: Removed the remaining T0 `0.75x` secondary resolution scale so all 8 non-pixel-art scenes now render at native `1.0x` tier resolution across T0-T3 (`paperclip` retains its quarter-screen pixel-art resolution).
- **`neon-street` facade/sign split (`fc6e6e3db`)**: Split upper-story wall signs (`wall_sign` / `wall_sign_alpha`) out of `facade_upper` and split `facade_shop` into glyph-free `facade_shop_lower` (`0.00` texture cycles) and `facade_shop_fascia` (x86_64 sRGB RMSE `0.000186-0.001251`).

### Locked-clock Radxa ZERO 3W A/B (`emoji-tunnel`, `1f7317822` vs `7625d901a`)

Measured on fixed snapshots (`et_bench`, 10 warmup + 60 measured frames, GPU 800 MHz `performance`, DMC 1056 MHz `performance`, `MESA_SHADER_CACHE_DISABLE=true`, `BIFROST_MESA_DEBUG=shaderdb`):

| Tier | Resolution | Baseline Avg / p95 (ms) | Hardware 3D Avg / p95 (ms) | Delta (Avg / p95) | Equiv. FPS | Wall (ms) | Spills (nz/total) |
|---|---|---:|---:|---:|---:|---:|---:|
| T0 | `224 x 168` | 4.22 / 4.46 | 3.77 / 3.97 | -10.8% / -11.0% | 265.6 | 1,914 -> 1,521 | 0 / 22 |
| T1 | `352 x 264` | 14.77 / 15.44 | 10.18 / 10.38 | -31.1% / -32.8% | 98.3 | 2,727 -> 2,022 | 0 / 22 |

### Unified 9-scene benchmark on Radxa ZERO 3W (`HEAD = fc6e6e3db`)

Measured on Radxa ZERO 3W (RK3566, `Mali-G52 r1 (Panfrost)`, OpenGL ES 3.1 Mesa 22.3.6) via headless EGL/GBM driving the real `visualizer::Visualizer` simulation and `visualizer_gl::GlVisualizerRenderer` (`aarch64-unknown-linux-gnu` `visualizer-bench`, `patchelf --set-interpreter /lib/ld-linux-aarch64.so.1`) with GPU pinned to 800 MHz (`performance`), DMC pinned to 1056 MHz (`performance`), `MESA_SHADER_CACHE_DISABLE=true`, `BIFROST_MESA_DEBUG=shaderdb`, 10 warmup frames + 60 measured warm frames per scene and tier, silent. Unchanged scenes were measured at `7625d901a` (SoC temperature 64.4 °C start, 70.0 °C end); `neon-street` and `emoji-tunnel` were re-measured at `fc6e6e3db` (SoC temperature 66.9 °C start, 70.6 °C end). Verified **434 of 434 compiled Bifrost shader stages across T0 (`202/202`) and T1 (`232/232`) compile with `0:0 spills:fills`**. Strict PASS/FAIL gating requires both `avg` and `p95` within budget (`T0 <= 50.00 ms` at 20 fps; `T1 <= 33.33 ms` at 30 fps).

#### T0 (`224 x 168`, native `1.0x`, 20 fps budget = 50.00 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (50 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 4.26 | 4.27 | 4.44 | 4.70 | 234.7 | 850.2 | 0 / 24 | PASS |
| `bellamy` | 3.57 | 3.55 | 3.71 | 4.05 | 280.3 | 2,799.9 | 0 / 9 | PASS |
| `crt-wall` | 7.99 | 7.96 | 8.44 | 8.66 | 125.1 | 1,264.8 | 0 / 21 | PASS |
| `emoji-tunnel` | 4.68 | 4.66 | 4.95 | 5.01 | 213.6 | 1,336.6 | 0 / 25 | PASS |
| `growth` | 7.02 | 7.02 | 7.08 | 7.29 | 142.5 | 643.8 | 0 / 18 | PASS |
| `meadow` | 4.21 | 3.88 | 6.32 | 7.45 | 237.5 | 2,233.6 | 0 / 30 | PASS |
| `neon-street` | 7.84 | 7.84 | 8.02 | 8.13 | 127.5 | 6,871.3 | 0 / 42 | PASS |
| `paperclip` | 4.26 | 4.28 | 4.43 | 4.52 | 234.6 | 981.6 | 0 / 9 | PASS |
| `torii-sea` | 9.54 | 9.49 | 11.08 | 11.81 | 104.8 | 925.7 | 0 / 24 | PASS |

All 9 scenes pass T0 with over 100 equiv. FPS across the board, and all 8 non-pixel-art scenes now run at full native `1.0x` tier resolution across T0-T3: `emoji-tunnel` moved from `3.71 ms` at `0.75x` to `4.68 ms` avg (`p95 4.95 ms`, `213.6 fps`) at full native `1.0x`, and `neon-street` dropped from `8.88 ms` (`86fb8d592` baseline) / `8.67 ms` (`7625d901a`) to `7.84 ms` avg (`-11.7%` vs baseline, `p95 8.02 ms`, `127.5 fps`, cold compile `6,871.3 ms`, `0 / 42` spills).

#### T1 (`352 x 264`, native `1.0x`, 30 fps budget = 33.33 ms)

| Scene | Avg (ms) | p50 (ms) | p95 (ms) | Max (ms) | Equiv. FPS | Cold compile (ms) | Spills (nz/total) | Gate (33.33 ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `armillary` | 6.58 | 6.59 | 7.10 | 7.17 | 152.0 | 855.3 | 0 / 24 | PASS |
| `bellamy` | 7.53 | 7.48 | 8.08 | 8.19 | 132.7 | 2,808.2 | 0 / 9 | PASS |
| `crt-wall` | 15.19 | 14.79 | 17.96 | 19.79 | 65.8 | 1,353.1 | 0 / 24 | PASS |
| `emoji-tunnel` | 10.21 | 10.22 | 10.46 | 10.48 | 98.0 | 1,403.7 | 0 / 25 | PASS |
| `growth` | 11.72 | 11.68 | 12.27 | 12.34 | 85.3 | 708.5 | 0 / 18 | PASS |
| `meadow` | 23.42 | 13.48 | 14.96 | 616.20 | 42.7 | 3,931.0 | 0 / 45 | PASS |
| `neon-street` | 18.66 | 18.31 | 21.01 | 21.30 | 53.6 | 8,832.7 | 0 / 54 | PASS |
| `paperclip` | 8.35 | 8.32 | 8.76 | 8.96 | 119.7 | 993.3 | 0 / 9 | PASS |
| `torii-sea` | 18.15 | 17.38 | 21.33 | 21.55 | 55.1 | 945.4 | 0 / 24 | PASS |

All **9 of 9 scenes pass T1 (`352 x 264` at 30 fps)** at native `1.0x` resolution with **0 spills across all 434 compiled Bifrost stages**: `emoji-tunnel` measured `10.21 ms` avg (`p95 10.46 ms`, `98.0 fps`, `0 / 25` spills), and `neon-street` dropped from `21.03 ms` (`86fb8d592` baseline) / `21.68 ms` (`7625d901a`) to `18.66 ms` avg (`-11.3%` vs baseline, `p95 21.01 ms`, `53.6 fps`, cold compile `8,832.7 ms`, `0 / 54` spills). (`meadow` T1 had a single mid-run 616.20 ms chunk-streaming/TF spike in the 60-frame window while steady-state p50/p95 stayed at `13.48 / 14.96 ms`.)

### `flutter-pi` embedded integration status on Radxa ZERO 3W

- Commit `c02509d56` wired up the `rune_gl_texture` C plugin in `linux/embedded/` for `flutter-pi`, registering the external GL texture on `flutter-pi`'s shared EGL context and bridging `rune_gl_create` / `rune_gl_set_scene` / `rune_gl_render` / `rune_gl_destroy` from `libhub.so`.
- The installed `/opt/rune-embedded/` kiosk bundle on the board is still a pre-`visualizer-gl` build (SkSL/Impeller path).
- Next step for full-stack embedded verification: rebuild the arm64 embedded bundle with `scripts/build_embedded.sh --arch=arm64`, deploy to a test directory on the Radxa ZERO 3W, and verify full-stack scanout cadence and power via `drm-scanout-record` + `measure.sh`.

### T0 20 fps to 30 fps policy evaluation (Historical — superseded by 30 fps AB-frame)

> **Historical note**: This evaluation predated T0 AB-frame offscreen time-slicing. Production T0 now runs at **30 fps** logical cadence via 60 Hz AB-frame time-slicing (`DeviceTier::T0 => 30` and `TierProfile.t0Profile.targetFps = 30`; see the AB-frame section below).

The previous T0 frame-rate cap (`20 fps`) was defined in two places:

- Dart: `TierProfile.t0Profile.targetFps = 20` in `lib/providers/visualizer_tier.dart`
- Rust: `DeviceTier::T0 => 20` in `DeviceTier::target_fps()` (`visualizer/src/scene/rv.rs`), enforced by `visualizer/src/lib.rs` (`paced_fps = fps.min(tier.target_fps())`)

Headroom comparison at T0 (`224 x 168`):

- **RK3566 (Mali-G52, Radxa ZERO 3W, measured at 800 MHz)**: Worst-case T0 scenes (`torii-sea` `7.06 ms` avg / `7.23 ms` p95; `emoji-tunnel` `6.89 ms` avg / `8.29 ms` p95) stay well under 9 ms.
  - At **20 fps (`50.00 ms`)**: `42.94 ms` avg headroom (85.9% idle) / `41.71 ms` worst-case p95 headroom (83.4% idle).
  - At **30 fps (`33.33 ms`)**: `26.27 ms` avg headroom (78.8% idle) / `25.04 ms` worst-case p95 headroom (75.1% idle). Even accounting for ~4-5 ms of `flutter-pi` Skia/KMS compositing overhead, RK3566 has ample margin for 30 fps at T0.
- **Allwinner A133P (PowerVR GE8300, estimated at ~1/3 Mali-G52 ALU throughput)**: Scaling Mali-G52 T0 render times by ~3x gives ~`21.2 ms` avg / ~`21.7 ms` p95 for `torii-sea` and ~`20.7 ms` avg / ~`24.9 ms` p95 for `emoji-tunnel` before adding ~5-8 ms of `flutter-pi` compositing overhead.
  - At **20 fps (`50.00 ms`)**: Estimated ~`29 ms` avg / ~`33 ms` p95 including compositing (clears `50.00 ms`).
  - At **30 fps (`33.33 ms`)**: Heaviest scenes (`emoji-tunnel`, `torii-sea`) approach or exceed `33.33 ms` p95 once compositing is included and risk uneven 30/15 fps pacing on a 60 Hz display.

**Recommendation**: Keep the global T0 production cap at **20 fps** until either (1) real Allwinner A133P hardware measurements confirm 30 fps p95 clearance with `flutter-pi` compositing, or (2) RK3566 / Mali-G52-class devices are mapped to a 30 fps tier/override after full-stack `flutter-pi` `rune_gl_texture` scanout verification on-device.

### Single-source `UPSCALE_FIXED_2X` spatial upscaler specialization

`UpscalerPipeline` (`visualizer-gl/src/upscale.rs`) automatically selects a lazily compiled exact-2x shader variant whenever `out_w == in_w * 2 && out_h == in_h * 2` (falling back to the generic shader for any non-2x scale, and overridable with `--no-fixed-2x` in `upscale-bench` or `RUNE_UPSCALE_NO_FIXED_2X=1`). Specialization is single-source: `inject_glsl_define` prepends `#define UPSCALE_FIXED_2X 1` right after `#version` without duplicating `.frag` files.

- **`sgsr1.frag` (kept)**: At exact 2x, `uInvOutSize * inSize == 0.5`, so `imgCoord = fragPx * 0.5 + vec2(-0.5, 0.5)` runs in parallel with `uv = fragPx * uInvOutSize` without reading `uViewportInfo.zw`, and its fractional part `pl` is strictly in `{0.25, 0.75}`. Inside the edge branch, `0.55 * (vec4(-2, -1, 0, 1) + pl)^2` collapses to a mirrored FP16 constant select (`(pl > 0.5) ? kD2 : kD2.wzyx` with `kD2 = vec4(0.859375, 0.034375, 0.309375, 1.684375)`), replacing 8 FP16 adds and 16 FP16 muls.
  - **Pixel parity (`512x384 -> 1024x768`, both `flip_y=false` and `flip_y=true`)**: `max_channel_diff = 1/255` (`mad = 0.00148`, `0` bad alpha, zero NaNs) on both AMD Radeon 780M and Mali-G52.
  - **Radxa ZERO 3W (`Mali-G52 r1`, Panfrost Mesa 22.3.6, GPU 800 MHz, DMC 1056 MHz)**: Bifrost `shaderdb` improved from `202 inst, 152 tuples, 24 clauses, 6.083 cyc, 130 qw, 0:0 spills:fills` to `203 inst, 146 tuples, 23 clauses, 5.833 cyc (-4.1%), 128 qw, 0:0 spills:fills`. Wall-clock timing improved at `224x168 -> 448x336` (`1.801 -> 1.754 ms` avg, `p95 1.854 -> 1.799 ms`), `256x192 -> 512x384` (`2.409 -> 2.125 ms` avg, `p50 2.241 -> 2.132 ms`), and `512x384 -> 1024x768` (`6.185 -> 5.798 ms` avg `-6.3%`, `p95 6.677 -> 5.842 ms` `-12.5%`).
  - **Linux (`AMD Radeon 780M`, Mesa 26.1.8)**: `512x384 -> 1024x768` measured `122.3 -> 125.2 us` avg (`p95 123.2 -> 126.0 us`, +2.9 us, negligible; T2/T3 use `Bilinear`, so `Sgsr1` only runs on T0/T1).
- **`cas.frag` (reverted)**: Replacing `textureLod(uSrcTex, uv + offset, 0.0)` with `textureLodOffset(uSrcTex, uv, 0.0, ivec2(...))` passed parity (`0/255` on AMD 780M, `1/255` on Mali-G52) and slightly helped AMD 780M (`115.5 -> 114.7 us` at `512x384`), but regressed on Mali-G52 Bifrost (`128 -> 132 inst`, `91 -> 96 tuples`, `84 -> 92 qw`, `3.708 -> 3.750 cyc`; `1.421 -> 1.529 ms` at `224x168`, `6.623 -> 6.762 ms` at `512x384`) because Panfrost packs an explicit offset operand into `TEXC`. Reverted to keep `cas.frag` optimal on mobile TBDR GPUs.

### Anime4K single-source core & GLES 3.1 compute fusion evaluation

All verbatim Anime4K v4.0 3DGraphics x2 CNN weights, biases, CReLU/ReLU activations, and NaN/Inf guards were consolidated into a single shared GLSL snippet (`lib/shaders/visualizer/upscale/anime4k_core.glsl`, inlined via `assemble_anime4k_shader` in `visualizer-gl/src/upscale.rs`) with zero regression on the 4-pass fragment pipeline.

A 2-stage GLES 3.1 compute + shared-memory fusion pipeline was implemented and benchmarked at `512x384 -> 1024x768` across `8x8`, `16x8`, and `16x16` workgroups and both packed FP16 (`uvec2` `packHalf2x16`) and `mediump vec4` shared tiles:
- **Stage A (`anime4k_conv01.comp`)**: Fuses `conv0` + `conv1` via a `(WG_X+2) x (WG_Y+2)` workgroup `shared` halo tile -> `RGBA16F` `imageStore`.
- **Stage B (`anime4k_conv2_d2s.comp`)**: Fuses `conv2` + `d2s` (each input-resolution thread computes all 4 sub-pixel residuals, blends with `GL_LINEAR` `uInput`, and writes the `2x2` output block via `RGBA8` `imageStore` honoring `flip_y`, followed by `glBlitFramebuffer` to `target_fbo`).

**Benchmark results (`512x384 -> 1024x768`)**:
- **Pixel parity**:
  - Linux (`AMD Radeon 780M`, Mesa 26.1.8, GLES 3.2): `max_channel_diff = 0/255` (`diff_px = 0`, `mad = 0.00000`, bit-exact for both `flip_y = false` and `flip_y = true`) across every compute and hybrid configuration.
  - Radxa ZERO 3W (`Mali-G52 r1`, Panfrost Mesa 22.3.6, GLES 3.1): `conv2_d2s.comp` alone (`hybrid_2d2s`) achieved `max_channel_diff = 0/255` (`diff_px = 0`), while `conv01.comp` hit a non-deterministic Panfrost Mesa 22.3.6 shared-memory race (`max_diff = 135/255`, `mad = 9.45`) even with explicit `memoryBarrierShared(); barrier();` and both packed `uvec2` and unpacked `mediump vec4` tiles.
- **Radxa ZERO 3W (`Mali-G52 r1`, GPU 800 MHz, DMC 1056 MHz)**:
  - **4-pass Fragment baseline (kept)**: `12.036 ms` avg (`p50 12.165 ms`, `p95 12.787 ms`). Bifrost `shaderdb` (all `2 threads`, `0:0 spills:fills`, `0.000 ldst`): `conv0` `117 inst / 4.500 cyc`, `conv1` `280 inst / 9.208 cyc`, `conv2` `154 inst / 4.958 cyc`, `d2s` `58 inst / 1.625 cyc`.
  - **Full 2-stage Compute (`conv01.comp` + `conv2_d2s.comp` + blit, rejected)**: `16.392–16.427 ms` avg (`p95 16.498–16.554 ms`, **+36.2% slower**). Both compute shaders stayed at `2 threads, 0:0 spills:fills` (`conv01`: `535 inst / 15.708 cyc / 12.000 ldst / 1 loops` packed FP16, `479 inst / 14.875 cyc / 12.000 ldst` vec4; `conv2_d2s`: `316 inst / 9.000 cyc / 8.000 ldst`).
  - **Hybrid Stage A (`conv01.comp` + `conv2.frag` + `d2s.frag`, zero blit, rejected)**: `15.099–15.243 ms` avg (`p95 15.244–15.359 ms`, **+25.4% slower**).
  - **Hybrid Stage B (`conv0.frag` + `conv1.frag` + `conv2_d2s.comp` + blit, rejected)**: `12.922–13.495 ms` avg (`p95 13.983–14.046 ms`, **+7.4% to +12.1% slower**).
- **Linux (`AMD Radeon 780M`, Mesa 26.1.8)**: Fragment baseline `293.2 us` avg (`p95 303.9 us`); `hybrid_01` `16x16` `281.4 us` (`-4.0%`); `comp` `325.2–346.8 us`; `hybrid_2d2s` `323.7–324.0 us`.

**Decision**: Keep the single-source `anime4k_core.glsl` refactor and **revert** the compute dispatch/shaders. On Mali-G52 Bifrost, `shared` memory is L1/L2-backed rather than dedicated scratchpad SRAM (`12.0 ldst` cycles/thread + `1.27x–1.56x` halo recomputation + barrier stalls), `imageStore` bypasses TBDR tile write-out (`8.0 ldst` + blit copy), and Panfrost Mesa 22.3.6 exhibits shared-memory corruption on `conv01.comp`. The 4-pass fragment pipeline with `glInvalidateFramebuffer` remains both faster and bit-exact on Mali-G52.

### T0 AB-frame offscreen time-slicing & secondary-scale rules

On `DeviceTier::T0` (`30 fps` logical cadence on a 60 Hz display), whenever a scene renders into a downscaled offscreen FBO (`out_w < width || out_h < height`), `GlVisualizerRenderer` splits each logical frame across two 60 Hz VSync ticks instead of running scene render + upscale/post + present in one VSync and idling on the next:

- **Phase A (odd VSync)**: Runs the scene pass into the offscreen scene FBO, caches `PendingAbFrame` metadata (`scene`, `tier`, `width`, `height`, `destination_kind`, `flip_y`, `out_fbo`, `out_tex`, `out_w`, `out_h`, `snapshot`, `profile`, `normalized_post`, `bloom_scale`, `bypass_tone_map`, `nearest_blit`), calls `gl.flush()`, skips `invalidate_fbo(out_fbo)`, and returns `RenderFrameOutcome::DeferredPhaseA` (`RUNE_GL_RENDER_DEFERRED = 0` over C FFI). Host runners skip swap/present (`markTextureFrameAvailable` / `eglSwapBuffers` / fence promotion; pull-based Linux `FlTextureGL` / `flutter-pi` holds the previous presented texture).
- **Phase B (even VSync)**: Skips scene rendering, restores `normalized_post`, executes `finish_post_now` (upscale + screen-space stylization/composite + Y-flip + `invalidate_fbo(out_fbo)`) into the current tick's target destination, clears `pending_ab_frame`, and returns `RenderFrameOutcome::Presented` (`RUNE_GL_RENDER_PRESENTED = 1`). Host runners present/swap as usual.
- **Safety & invalidation**: `pending_ab_frame` is invalidated cleanly (and its offscreen FBO discarded) if `(width, height)`, `tier`, `active_scene`, `destination_kind`, `flip_y`, shader hot-reload, or ping-pong clear state changes before Phase B runs, or on `set_scene`, `set_tier_override`, `set_ab_slicing_enabled(false)`, `step_warmup`, `render_snapshot_to_fbo`, or `destroy`. T1/T2/T3 and any 1:1 non-downscaled pass (`out_w == width && out_h == height`) bypass AB-slicing completely and execute the single-tick path unchanged.
- **Dart ticker pacing & T0/T1 GL-side `0.5x` rendering**: `TierProfile.usesGlInternalHalfRes` (`t0` and `t1`) supplies a display-sized Flutter target texture (capped at `1024x768` on T0 and `1920x1080` on T1, even dimensions) instead of shrinking the Flutter texture to `0.35x`/`0.55x`. `GlVisualizerRenderer` renders all 7 continuous 3D scenes internally at `0.5x` (`(width / 2).max(2) x (height / 2).max(2)`) and upscales 2x in `finish_post` via the per-scene policy (`SceneCnn`, `Sgsr1`, `Cas`, or `Bilinear`). `TierProfile.usesAbTimeSlicingForScene` (`tier == t0 && targetFps == 30`, allowlisting the 8 downscaled native GL scenes and excluding `meadow`, `validation`, and non-GL scenes) runs `RuneGlTextureView` at 60 Hz VSync so odd ticks execute Phase A (`0.5x` scene render + `glFlush`, no present) and even ticks execute Phase B (2x upscale/post + present) for smooth **30 fps AB-frame** coverage while `meadow` and `validation` stay on 30 fps `TierFramePace.shared`.
- **Secondary per-scene scale audit**: Continuous 3D scenes keep a single clean `0.5x` internal GL scale on T0/T1 (and `1.0x` on T2/T3) with zero redundant per-scene double-downscales. Intentional non-1:1 internal buffers are preserved: `paperclip` (`0.25x` with `nearest_blit = true` and `spec.pixelArt` skipping tier downscale), `meadow` (pixel-art grid with `nearest_blit = true`), and `crt_wall`'s `0.30x` oscilloscope sub-texture drawn inside the CRT screens.

### Per-scene 2-layer luma-residual CNN (`SceneCnn`)

`UpscaleAlgorithm::SceneCnn` (`visualizer-gl/src/upscale.rs`, `visualizer-gl/src/upscale_cnn_weights.rs`) integrates trained per-scene, per-tier 2-layer luma-residual CNN weights (`404` FP16 parameters per blob, `824 bytes` in `RCNN` v1 format) into a single shared 3-pass GLSL pipeline:

- **Shaders**: `lib/shaders/visualizer/upscale/scene_cnn_conv0.frag` (`3 -> 4` 3x3 conv at `inW x inH` into pooled `RGBA16F`), `scene_cnn_conv1.frag` (`8` CReLU channels `-> 4` 3x3 conv at `inW x inH` into pooled `RGBA16F`), and `scene_cnn_d2s.frag` (2x Depth-to-Space luma residual added to `GL_LINEAR` upsampled input RGB at `outW x outH`, honoring `uFlipYHeight` and discarding transient intermediates via `glInvalidateFramebuffer`).
- **Same-tier training & edge-preserving gradient L1 loss (`scripts/train_scene_upscaler.py`)**: Models are trained on same-tier spatial SR pairs (`T0 0.5x -> T0 1.0x`, `T1 0.5x -> T1 1.0x`, `T3 0.5x -> T3 1.0x`, `512x384 -> 1024x768`, 160 train / 40 held-out val pairs) with spatial finite-difference gradient L1 (`0.15 * (|dx(pred)-dx(hr)| + |dy(pred)-dy(hr)|)`) added to `pair_l1_temporal_loss` so 1-px highlights (sea crosses, thin rings, neon lines) stay crisp instead of smoothing under pure L1.
- **`torii-sea` half-res sea-mark fix (`lib/shaders/visualizer/torii_sea/sea_frag_body.glsl`)**: Under `RV_LITE` (T0/T1), unified `GAP = MARK_GAP` (`1.6 m`) so T0/T1 sea marks align 1:1 in world space with T2/T3 while keeping the fast 2x2 cell loop, and gated the half-res `px1` minimum radius (`0.45 * px1`), arm floor (`0.36 * px1`), and AA feather (`0.65 * px1`) tightening in `markAtProj` on `uTierInfo.z < 0.75` so 0.5x half-res crosses do not double in screen thickness before 2x upscaling while 1.0x native T0/T1 rendering never under-filters.
- **Embedded weights**: 7 deployed winning FP16 blobs (`5,768 bytes` total in `visualizer-gl/assets/upscale_cnn/`): `emoji-tunnel` (`t0`, `t1`, `high`), `torii-sea` (`t0`, `t1`, `high`), and `growth` (`high`). `armillary`, `bellamy`, `crt-wall`, `neon-street`, and `growth` (`t0`, `t1`) blobs are pruned so only deployed winners are embedded.
- **Per-scene policy** (all `sharpness` values normalized to `[0.0, 1.0]`):
  - **T0 / T1**: `emoji-tunnel` and `torii-sea` use `SceneCnn` with their same-tier `t0` / `t1` weights (falling back automatically to `Sgsr1` if `out != 2*in`, `RGBA16F` is not renderable, or weights are absent); `growth` and `bellamy` use `Sgsr1` (`0.50`); `armillary` uses `Sgsr1` (`0.75`); `crt-wall` uses `Bilinear`; `neon-street` uses `Bilinear` on T0 and `Cas` (`0.20`) on T1; `paperclip` and `meadow` use `Bilinear` (`nearest_blit` preserved).
  - **T2 / T3**: `Bilinear` by default at full native resolution; when half-res is active (`halfres_policy_for_scene`), `emoji-tunnel`, `growth`, and `torii-sea` use `SceneCnn` (`high` weights), `armillary` uses `Sgsr1` (`0.75`), `bellamy` uses `Sgsr1` (`0.50`), `neon-street` uses `Cas` (`0.20`), and `crt-wall` / `paperclip` / `meadow` use `Bilinear`.
