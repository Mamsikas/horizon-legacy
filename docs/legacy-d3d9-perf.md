# TZ3 engineering log: P0 submission baseline

2026-11-19. Source baseline (local checkout and fetched `dx9-dev`):
`9ef29e6bba219e1805f5be1d6636b67a0cfce0c6`. Upstream remains `df50a07e73`.
Work goes directly to the owner's `dx9-dev`, as requested. No FPS improvement is
claimed. This is **P0a**, a bounded first diagnostic patch, not completion of P0
or acceptance of TZ3. Dense SWVP windows remain the next experiment after evidence.

## Original captures re-read

The six original files were decoded with Python protobuf classes generated from
`crates/horizon-perf-format/proto/horizon/perf/v1/capture.proto` at the baseline,
after gzip decompression. Means below divide SpanSummary wall totals by its frame
count; nested stages are not added to their parent. FPS is count / Stop.t.

| Capture | Seconds / frames | FPS | Renderer ms | Solid ms | Translucent ms | Entity DRAW ms | GUI ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA standing | 59.923 / 1905 | 31.79 | 25.777 | 11.872 | 9.510 | 0.025 | 2.668 |
| GMA serverwalk | 79.341 / 973 | 12.26 | 57.810 | 31.190 | 3.486 | 13.205 | 4.982 |
| RTX DX9 | 66.790 / 11132 | 166.67 | 4.383 | 1.879 | 0.605 | 0.078 | 0.079 |
| RTX OpenGL | 74.790 / 16463 | 220.12 | 3.359 | — | — | — | — |
| RTX DX12 | 69.378 / 23688 | 341.43 | 2.290 | — | — | — | — |
| RTX Vulkan | 66.805 / 24902 | 372.76 | 2.137 | — | — | — | — |

Serverwalk's 5–10 s / 35–40 s blocks have Entity DRAW means of 32.962 / 35.321 ms
per frame. The separate upstream entity preparation is outside this work's scope.
DX9 captures have empty Build.commit; modern version names `dd67b76`. Build.profile
alone does not prove matching compiler/LTO flags. These are not a paired API test.

All six captures have zero GpuPasses/GpuFrames and no timeline chunks. Exact
capture-wide frame or renderer p50/p95/p99 cannot be reconstructed. The frame
histogram bounds GMA standing p50/p95 to [30,40) ms, p99 to [50,75) ms; serverwalk
to [75,100), [100,150), [150,250) ms respectively. TimingSummary's slowest 1% mean
is 137.297 ms standing and 162.165 ms serverwalk. Do not substitute per-second
median averages for capture-wide percentiles.

`gmalog.log` confirms Chell 1.8b, GMA3150 HAL SWVP, no hardware VS, PS2, resize to
1024×600, six sprite pages and 54 animated layers. Periodic stats were absent.
Original captures/logs remain external; do not commit player data.

## Diagnostic implementation

`horizon-client-d3d9/submit-profile` compiles a fixed-size collector (compile-time
limit 16 KiB per device, no COM resources). Without this feature, COM accounting
macros expand to the original expression, and pass markers are empty inline
methods. The renderer's original coarse diagnostics remain available.

`legacy-d3d9-dev` forwards through the game/client/render manifests to
`horizon-client-d3d9/dev-diagnostics`, which includes `submit-profile` and defaults
logging on. These manifest changes only select DX9 diagnostics; gameplay code is
unchanged. `tools/build_win7_client.sh` selects it on `dx9-dev`; `WIN7_D3D9_DEV=1`
selects it explicitly elsewhere and `WIN7_D3D9_DEV=0` builds the ordinary path.
`HORIZON_D3D9_LOG_STATS=0` overrides dev logging off; `=1` enables it. No player
settings are read or written by these switches. Release profile, build-std,
ThinLTO, CPU flags, audio, package layout and import policy are retained.

| File(s) | Responsibility |
| --- | --- |
| D3D9 `submit_profile.rs` | Fixed pass counters, bounded NumVertices histogram, sampled existing thread CPU timer, window log |
| D3D9 `device.rs`, `gui_device.rs` | Account at the actual COM call sites, after existing cache decisions; successful draw arguments and copied bytes |
| D3D9 `lib.rs`, `Cargo.toml` | Diagnostic API/features and shared env/default policy |
| Render `legacy/frame.rs`, `legacy.rs` | Pass boundaries, all-frame window report, error/Present closure, shared logging policy |
| Render/client/game `Cargo.toml` | Feature forwarding only |
| `tools/build_win7_client.sh` | Dev feature selection, embedded source/compiler identity, sidecar build metadata |
| `packaging/win7-client/TESTING.txt` | Packaged default-log and same-scene overhead instructions |

The pass labels are Outside, Begin, Prepare, Solid, DynamicEntities,
StaticEntities, Translucent, Effects, Gui, Present. Prepare includes texture
patches/animations, visibility and residency work. Solid includes cold draws and
index-plan work. DynamicEntities includes world primitives and the early/late
`frame.entities` calls. StaticEntities covers the visible static section loop.
Effects includes sky, additive/through overlays, weather, lines, hand and resolve.
Gui covers the existing GUI path. Thus these new boundaries do not exactly match
every existing profiler span; they must not be added to the old span totals.

Every ~5 s, `D3D9 submit_window` gives elapsed seconds, started/presented/aborted
frames, followed by one `D3D9 submit pass=...` line per pass. These are **window
totals**, not last-frame values. Initial Outside totals include startup and pack
loading; later Outside totals include uploads before render. Failed frames are
included explicitly, not silently divided into successful frames. Reset and pack
reuse keep the collector with its device owner; no native resource is retained.

`D3D9 submit_schema` names the fixed array order. `com` counts actual COM calls
attempted (including ones returning errors); `failures` counts their errors.
It covers DIP/DP, stream/indices/texture/transform/VS/PS/render/sampler/TSS calls,
VB/IB create/lock/unlock, ordinary texture patch lock/unlock and Clear.
`cache_requests` means render/sampler/TSS requests reaching those low-level
caches, after the whole DrawState cache; `state_requests` and `transform_requests`
count facade requests. These are different levels, not interchangeable counts.

`dip_num_vertices` sums the successful DIP NumVertices arguments, including index
holes. It is **not** a unique vertex count or a measured SWVP transformation count.
`dip_ranges`, min/max, and p50/p95 power-of-two upper bounds describe these
arguments; quantiles are approximate bucket bounds. DP vertices, XYZRHW screen
vertices, triangles and lines are separate. `upload_bytes` records copied payload
bytes for immutable VB, transient VB, IB and ordinary texture patches, not driver
bus traffic or newly allocated capacity. Option-change mip replacement/readback
helpers and arbitrary driver-internal operations are outside this accounting.

No timers, strings or allocations are added per draw. All-frame pass wall timers
run at pass boundaries. Once per 64 started frames, the same boundaries also use
the existing `thread_cpu_time()`; only paired successful CPU samples contribute
to sample_cpu_ms/sample_wall_ms, with unavailable counts reported. Sum sampled
segments for a pass before forming a CPU/wall ratio. CPU duration includes driver
CPU and SWVP, and its Win7 resolution limits short-pass interpretation. It does
not identify GPU execution. `gpu_timing=not_instrumented` is explicit: query support
has not been tested and must not be described as unsupported hardware.

## Owner's first hardware run

Use the same dev EXE for both diagnostic overhead modes; keep graphics settings
and scene fixed. The dev package already enables logs, so no environment setup is
needed for the first run. Warm up the exact standing scene, then:

```
/profiler start client
# stay in the scene 60–90 s
/profiler stop client
```

Repeat for the fixed server route, preferably twice. Preserve each `.hzperf` and
its `latest.log` before the next run. Record package SHA256/build-info, actual
window/color/VP, driver, settings and route. Then restart the same EXE with
`HORIZON_D3D9_LOG_STATS=0` and repeat, preferably in A-B-B-A order. This measures
the whole diagnostic mode's overhead; compiled-out production comparison is a
separate build. Never alter resolution/settings automatically for this test.

Supply these pairs on GMA first, then an RTX DX9 control and HD4570 smoke when
available. Check the startup SHA/caps, nonzero Solid/Translucent/Gui totals,
separate static/dynamic entity totals where present, and failures/aborted counts.
Check fog/light, water/glass layering, glint/skin/items/armour, static block
entities, HUD/chat, particles/weather/animations, resource reload/pack/world
change, resize, minimize/restore and device loss. These visual/hardware checks
have not been performed in the Linux build environment.

## Remaining P0 and next decision

Local checks: 29 D3D9 unit tests (including sparse NumVertices accounting and
aborted-frame pass attribution); diagnostic Clippy with warnings denied on Linux
and Win7 x64; Win7 x64 compile without the diagnostic feature; 15 import-policy
tests; public-tree and layer checks passed. The preliminary x64 COM ABI probe
passed the strict Win7 import audit. The modified Rust module graph passes
`cargo fmt --all -- --check`. Full `pr_ready` also scans upstream standalone
gameplay files and reports inherited formatting failures, including
`game/world/persist/passenger_graph.rs` and `game/world/runtime_levels_tests.rs`;
both were checked against the baseline and are byte-identical. They are outside
this patch. No shader bytecode changed; an SDK recompile and hardware visual,
Reset/resize, x86/x64 runtime and HD4570 smoke tests have not been performed here.

The first GMA counters and on/off captures have now been supplied (see below).
P0 as a whole is not accepted: the independent RTX control and remaining
instrumentation are still open.
Per-material/page/overlay/atlas-clipping counters, entity convert-vs-submit and
GUI patch/cache attribution, solid density/reuse distributions, asynchronous
GPU queries and synthetic controlled driver tests are still open. This patch
does not infer their values from wall times. First use the split pass table and
NumVertices/draw volumes to choose the next small measurement or gated SWVP
dense-window experiment. No geometry/state optimization has been accepted yet.

## GMA on/off results, analyzed 2026-11-21

Owner supplied `standing_log.hzperf`, `walk_log.hzperf`, `latest_1.log` (logging
on) and `standing.hzperf`, `walk.hzperf`, `latest_2.log` (off), recorded on
2026-11-20. They report zero external background load and repeatable standing
and walk scenes. These are two application launches with longer recordings.
LOG1 confirms clean source `fc813ed9fece4e115380533c5c7d0827ab26c045`, pinned
compiler, GMA3150/Chell 1.8b, HAL SWVP/FFP/PS2, RGB565, INDEX16 and SYSTEMMEM
static VBs; both logs confirm the adapter/VP/formats and 1024×600 during captures.
LOG0 suppresses the new SHA line, so its same-EXE identity also relies on the
owner's pairing. No settings were changed by the diagnostic mode.

| Scene | Logging | Seconds / frames | FPS | Renderer ms | Solid ms | Entity DRAW ms | Translucent ms | GUI ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| standing | on | 120.579 / 4915 | 40.762 | 19.055 | 8.487 | ~0.02 | 7.001 | 2.063 |
| standing | off | 120.522 / 4395 | 36.466 | 22.503 | 10.343 | ~0.02 | 8.429 | 2.236 |
| walk | on | 150.952 / 1707 | 11.308 | 63.131 | 32.888 | 15.831 | 3.792 | 5.023 |
| walk | off | 153.371 / 1727 | 11.260 | 62.939 | 32.633 | 15.992 | 3.770 | 5.070 |

Walk's differences (+0.43% FPS, +0.30% renderer wall with logging) show no large
diagnostic slowdown in this pair; they do not establish exact zero overhead.
Standing's higher logged FPS is not a logging speedup. In the unlogged capture,
Solid changes from ~8.5 ms to ~12.1–12.5 ms over a long middle interval, then back
to ~8.4 ms; translucent changes in parallel (~7 → ~10 → ~7 ms). This occurs within
one recording, even with zero external background load. Frequencies/thermals/GPU
clocks were not captured, so the cause is unknown. Longer runs expose this change
but do not replace independent repetitions. No new calibration run is required
to select the first experiment.

Use complete native windows wholly inside capture boundaries, with a conservative
one-second margin for log timestamp truncation: standing 23 windows / 4716 frames;
walk 29 / 1646. All selected windows have zero aborted frames and zero recorded
COM failures. Frame-weighted native means (new pass boundaries):

| Scene / pass | Wall ms | DIP/frame | Sum NumVertices/frame | Mean DIP width | VB locks/frame | Transient bytes/frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| standing solid | 8.522 | 43.00 | 24624 | 573 | 0 | 0 |
| standing translucent | 7.019 | 26.00 | 20108 | 773 | 0 | 0 |
| walk solid | 32.734 | 285.59 | 86552 | 303 | 0 | 0 |
| walk dynamic entities | 13.661 | 115.96 | 8401 | 72 | 115.96 | 268823 |
| walk static entities | 2.896 | 18.03 | 1993 | 111 | 18.03 | 63763 |
| walk translucent | 3.765 | 18.86 | 10234 | 543 | 0 | 0 |

The heaviest logged dynamic window reaches 37.64 ms/frame and 362.3 DIP/VB locks
per frame. Static windows can also reach 13.65 ms; they are not the average
majority. A persistent static cache alone cannot remove the dynamic cost.
Existing arenas/plan reuse and GUI preprojection are active; this is confirmation
of existing features. Terrain performs no per-frame VB uploads in these windows.

Terrain standing solid/translucent both take ~0.35 microseconds per requested
vertex despite different texture-bind counts (2 vs 23/frame). Walk gives
~0.38/~0.37. These descriptive ratios and the large vertex volume make blindly
widening SWVP index windows risky; they do not prove pure transform cost or rule
out GPU pixel work. Sparse per-pass CPU samples are too coarse for exact stage
percentages (some CPU/wall ratios exceed 1). GPU timestamps remain unimplemented.

Next bounded experiment: P1-B1 upload granularity for dynamic entities, before
the separate persistent-static-cache change. Preserve existing material/alpha
order, draw count and tight NumVertices; reduce ordinary base-geometry VB locks.
Keep logging mode equal between baseline/candidate. No FPS gain is accepted yet.

## Dynamic entity staging experiment (a974 history; subsequently reverted)

This section records the a974 implementation. The hardware outcome and rollback
below supersede its live-switch/default instructions.

The first candidate changes only upload granularity for `draw_entities` phases
0/1 on software VP. Existing per-quad conversion, HUD-page batches followed by
sprite batches, state/texture draws and final glint order stay intact. It copies
already converted base vertices into one scratch vector, calls the existing
DISCARD/NOOVERWRITE ring once, then draws each original batch using a checked
base offset and tight `MinIndex=0` / `NumVertices=batch length`. The shared INDEX16
quad IB and full 32-byte FFP vertices are unchanged. It neither expands quads to
six vertices nor merges material draws. Glint, static block entities (phase 2),
hand, effects and hardware VS2 retain the previous submission path.

Only dev SWVP starts with staging enabled (`B_staged`). The owner requested dev
defaults instead of additional experiment environment variables. Focused
`Ctrl+Shift+F12` switches between `B_staged` and `A_baseline` at frame boundaries,
without restart or saving settings. The mode is logged; an existing native
counter window is emitted before switching, and the next five-second window
starts afresh. Chat captures contain corresponding `d3d9_entity_mode_*` parent
spans and `d3d9_dynamic_entity_convert` / `d3d9_dynamic_entity_submit` children.
The latter submit span includes consolidation, buffer upload, draws and glint;
it is elapsed wall time, not pure CPU or GPU time. Dev/production selection uses
the existing `legacy-d3d9-dev` feature; normal packages do not select this path.

The scratch reservation is bounded by `Device::max_vertices()` (at most 65532
vertices / 2097024 payload bytes), accounted in the renderer CPU census. There
is one extra CPU copy and no additional native VB, immutable shadow or geometry
cache. A whole phase exceeding the limit or a failed reservation uses baseline
unchanged. A failed stage before any draw falls back; device-lost errors propagate
to the existing lifecycle. Staged tokens hold only the owner/generation/range,
no DEFAULT COM resource. Another upload or Reset invalidates them; they are
consumed before glint uploads. No cross-frame geometry survives to require pose,
lighting, resource-pack or section-revision invalidation.

Expected result to test, not an accepted gain: fewer DynamicEntities VB locks at
the same route locations, with unchanged draw count, sum NumVertices, triangles,
payload bytes and image. Base geometry needs at most one lock per eligible
early/late call; glint/world-primitive uploads and whole-phase fallbacks remain,
so total DynamicEntities locks need not equal two. Texture binds and SWVP work
are deliberately preserved. Extra copying, larger DISCARD reservations or driver
behavior can make this slower. Static entities and solid terrain are separate
experiments and have not been optimized by this patch.

Use the same new dev EXE for both live modes with logs on. Record the warmed-up
fixed route separately in B/A/A/B where practical, returning to its same start;
do not repeat the old log-on/off calibration. Check the nearly entity-free
standing scene for regression, plus skins, glint/armour/items, alpha/depth,
resource/world changes, resize and minimize/restore. Preserve the `.hzperf`
captures and the shared log. GMA, HD4570, visual/Reset and hardware pacing
acceptance remains pending. Work is committed directly to `dx9-dev` at the
owner's request; no integration PR to `main` is part of this iteration.

Changed implementation files: D3D9 `device.rs` / `geometry.rs` add checked staged
quad submission; `dev_control.rs`, `lib.rs` and its Cargo feature list provide
the focused dev hotkey and dev-build selection; legacy `frame.rs` / `legacy.rs` add
the bounded stream, fallback, mode labels and wall spans; `legacy/compat.rs`
accounts for its CPU storage. Packaging `TESTING.txt` describes the live pair.
No shaders, game inputs, settings files or upstream preparation change. The
existing Win7 package workflow also runs on pushes to `dx9-dev`, so direct dev
commits produce both packages without a PR. Its build/audit steps are unchanged.

Local candidate checks: 31 D3D9 CPU unit tests passed (including ring-offset
range validation and one-toggle-per-key-press behavior); D3D9 Clippy with warnings
denied passed on Linux and Win7 x64 with diagnostics, as did a Win7 x64
diagnostics-off compile. The Windows dev renderer compiles. Workspace module
formatting, 15 import-policy tests, layer and public-tree checks passed. These
checks establish neither a driver speedup nor the visual/Reset cases above.
An unfiltered renderer/dependency Clippy run stops on the inherited
`unnecessary_lazy_evaluations` in
`horizon-world/src/worldgen/structure/piece_limited.rs:534`; that file is
byte-identical to the tested baseline and is outside this renderer patch.

## Package validation for a974320ab6

Binary source: `a974320ab69ba16959fd1b96ac31589a8c739406`; measured input
baseline: `fc813ed9fece4e115380533c5c7d0827ab26c045`. Both jobs of
[Win7 run 44867167769](https://github.com/Mamsikas/horizon-legacy/actions/runs/44867167769)
succeeded on 2026-11-21. Each compiled the full client with pinned build-std,
legacy ThinLTO and the existing SSE targets, passed the Win7 client import audit
and COM ABI probe, 29 normal D3D9 CPU tests and 15 import-policy tests.

| Package | Artifact | GitHub uploaded-ZIP SHA256 |
| --- | --- | --- |
| x64 | [14692957442](https://github.com/Mamsikas/horizon-legacy/actions/runs/44867167769/artifacts/14692957442) | `d0f449a0b62c9e73b4e970cdad9d9c66008ff93611ba0c4385c5797d5033d98c` |
| x86 | [14692981730](https://github.com/Mamsikas/horizon-legacy/actions/runs/44867167769/artifacts/14692981730) | `6e34a49f41b889ef863d4d078f2b9fa607764d387eb17522aea5667dab6403ee` |

API digests match the CI upload logs. Independent local ZIP rehash/extraction
was blocked by HTTP 403 from the environment's file-storage proxy; these are
GitHub's digests. Retain package `build-info.txt` and internal `SHA256SUMS`.

The full local `pr_ready --quick --base fc813ed9fece4e115380533c5c7d0827ab26c045`
completed on the unchanged candidate worktree in 38m28s and is **not green**.
It reports nine standalone-format command failures in the two unchanged gameplay
files noted above, workspace Clippy warnings, and Python 1985 run / 4 failures /
63 errors / 13 skips. Displayed Python failures include removed upstream runner
and coverage assumptions and a prebuilt-game XZ fixture mismatch; remaining
Python causes were not diagnosed in this DX9 iteration. Rust tests report 2690
passed / 32 failed; the failures are in modern/wgpu renderer tests. Their causes
were not diagnosed here either. Ten doc-tests passed. Public-tree, repository
hygiene, layer, address, export-list and test-stand-in checks passed. No unrelated
upstream test or gameplay code was changed to make this run green.

Next evidence is the complete previous ~150-second GMA walk, using the same new
EXE in B/A/A/B where practical, with separate chat captures and one shared log.
Hold the focused hotkey about half a second at low FPS; keep diagnostics enabled
and remove the previous `HORIZON_D3D9_LOG_STATS=0` override. Standing is the
regression control. Hardware FPS/image/Reset/HD4570 acceptance remains pending;
no optimization win is claimed by these builds.

## a974 GMA result and rollback, 2026-11-21

The owner supplied `profile-20261121-061823Z.hzperf` (standing),
`profile-20261121-062238Z.hzperf` (walk) and `latest (12).log`. Startup confirms
clean a974320ab69ba16959fd1b96ac31589a8c739406, the pinned compiler, GMA3150
Chell 1.8b, HAL SWVP/FFP/PS2 and 1024x600/RGB565. Both captures contain only
`B_staged`. The first logged hotkey transition was 13:25:37, after the walk
ended at about 13:25:08; the owner correctly reported recording B only. The
switch lacked visible feedback and is removed rather than requiring the owner
to infer its state from logs.

The existing fc813ed captures are valid reference A runs. Restarting the game
between matched builds does not invalidate an A/B. A same-EXE switch was an
optional control, not an acceptance requirement. Small differences still need
repetition and comparable workload before assigning a causal speedup.

| Capture | FPS | Renderer ms | Solid ms | Entities ms | Translucent ms | GUI ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| fc813 standing, log on | 40.762 | 19.055 | 8.487 | ~0.02 | 7.001 | 2.063 |
| a974 standing B | 35.340 | 23.173 | 10.699 | 0.029 | 8.439 | 2.401 |
| fc813 walk, log on | 11.308 | 63.131 | 32.888 | 15.831 | 3.792 | 5.023 |
| a974 walk B | 11.529 | 61.787 | 32.734 | 14.926 | 3.701 | 5.090 |

In wholly capture-contained native windows, walk DynamicEntities VB locks fell
115.96 -> 4.66/frame (-96.0%), while DIP stayed close (115.96 -> 114.50), summed
NumVertices 8401 -> 8442 and transient payload 268823 -> 270143 bytes/frame.
All selected a974 windows were B, with zero stage fallbacks, aborted frames or
recorded COM failures. The mechanism worked on real GMA. Dynamic pass wall barely
changed (13.661 -> 13.433 ms); overall walk FPS differs by only +1.95%, which is
not an established gain. Static pass wall/draw count also changed despite its
code being untouched (2.896 -> 2.137 ms; 18.03 -> 4.50 DIP/frame); that difference
cannot be credited to dynamic staging. Standing performed no entity staging
groups, yet its terrain/GUI were slower. Earlier unlogged standing was also
slower than logged standing (36.466 FPS), illustrating the unresolved variation.
The poorer standing result is recorded; clocks/GPU execution are not measured.

New walk spans split dynamic work into 4.888 ms conversion and 8.087 ms submit
per frame (sum the early/late sibling spans only). In the five-second block at
t=115 s, conversion reaches 14.169 ms, submit 27.646 ms and the enclosing early
entities stage 50.824 ms/frame. Do not add that parent to its children. F3's large
entity cost therefore remains real. Submission includes driver/SWVP/GPU waits,
state, draws and glint; conversion is DX9 work, separate from upstream prepare.

Decision: no accepted FPS gain justifies the additional copy/reserved 2097024
bytes. Restore the original per-batch uploads and remove the hotkey, staged-quad
API and scratch census entry; retain the convert/submit spans. This is an
unproven/neutral experiment, not a confirmed regression or improvement. No new
calibration capture or mandatory in-game switch is requested. GPU timestamps,
per-material/clip attribution and hardware compatibility smoke remain open.

## Next candidate: within-frame stream-0 binding reuse

Following rollback e21b18494f984bc51319dd40a27c7c6f0741319e, the next independent
change targets measured actual `SetStreamSource` calls: 286.8/frame in walk solid,
114.5 in dynamic entities, 43/26 in standing solid/translucent. These are setter
calls per draw, not proof that all of those calls change the bound buffer. The
copy experiment's weak wall-time result argues against retaining extra copies;
this trial instead removes redundant API requests without repacking any geometry.

Only dev software VP enables reuse. One stream-0 key stores the native VB
identity, byte offset and stride. An identical successful binding skips the
setter; a changed key submits the original call. Failed calls clear the key.
All six draw binding paths, including Full32, hardware compact calls and GUI
XYZRHW28, use the same helper. Hardware VP and ordinary packages still submit
every setter; their vertex formats and draw arguments stay unchanged.

The key is non-owning (24 bytes on x64, 16 on x86), with no allocations or extra
VB references. D3D9 already retains the currently bound VB, preventing identity
reuse while it remains bound. StateCache's existing per-frame reset clears it;
real Reset clears it before dropping/unbinding DEFAULT resources, including a
failed reset. Both dynamic rings also clear it on DISCARD as a conservative
rename barrier. NOOVERWRITE writes do not change stream identity/layout. The
only direct setter outside the helper is Reset's null bind, explicitly covered
by invalidation. Input declarations, FVF changes, render targets and transforms
are still set by their original paths. No cross-frame coherence is assumed.

`stream_requests` is an added scalar in the existing per-pass log; COM array
order/meaning and the three old cache-request counters are unchanged. It counts
logical draw binds; the COM SetStreamSource column includes actual calls,
including Reset's explicit null bind. No per-draw timer/string/allocation is
added. The hotkey and all a974 consolidation storage remain removed. There is
one default strategy per binary, identified by build SHA and the startup
`stream0_cache enabled=...` line, with no experiment environment variable.

Compare this candidate primarily with the existing fc813 reference: it restores
that upload strategy and adds only stream-bind reuse plus diagnostics. The a974
run remains useful context, but differs in upload granularity. Keep the same
settings/full route and retain logs/profiles. Expected evidence is fewer actual
SetStreamSource calls than stream_requests at matching geometry/draw volumes;
any frame-time gain, driver quirks, visual correctness and hardware pacing remain
unconfirmed. This is another bounded hypothesis, not a promised FPS improvement.

Local candidate checks passed: 30 diagnostic D3D9 CPU tests (including native
binding coherence across buffer/layout changes, failed calls, invalidation and
disabled mode), Clippy with warnings denied on Linux and Win7 x64, diagnostics-off
Win7 x64 compile, module formatting, repository hygiene and 15 import-policy
tests. Native package audits and actual GMA/HD4570 smoke are separate checks.

## Package validation for 27cfa36de1

Executable source: `27cfa36de122bcee9b97a2cb7e5b168838466fbd`, following the
separate rollback `e21b18494f984bc51319dd40a27c7c6f0741319e`. Both jobs of
[Win7 run 44878880554](https://github.com/Mamsikas/horizon-legacy/actions/runs/44878880554)
passed full build-std/ThinLTO client compilation, Win7 client import audit, COM ABI
probe, 28 normal D3D9 CPU tests and 15 import-policy tests.

| Package | Artifact | GitHub uploaded-ZIP SHA256 |
| --- | --- | --- |
| x64 | [14697666951](https://github.com/Mamsikas/horizon-legacy/actions/runs/44878880554/artifacts/14697666951) | `d9bda76fa5cd6b5e91f3df3f0a871ebc94801d08c130ab1e5797171e3088b67c` |
| x86 | [14698311086](https://github.com/Mamsikas/horizon-legacy/actions/runs/44878880554/artifacts/14698311086) | `92af47b427243fc091b4e7f72cdf21b2f9b9d1c70d850f3ea6fa31ea9bd20ac3` |

API digests match the CI upload logs; no independent local ZIP rehash was
performed because file-storage access returned HTTP 403 in the previous
iteration. Retain the package's build-info and internal SHA256SUMS.

Full local `pr_ready --quick --base e21b18494f984bc51319dd40a27c7c6f0741319e`
finished on the unchanged candidate worktree in 3m18s: 28 D3D9 tests, public tree,
repository hygiene, layers, addresses, export lists and test stand-ins passed.
The broad gate is **not green**: the same inherited standalone-format/Clippy
issues and Python 1985 run / 4 failures / 63 errors / 13 skips remain. No upstream
code/tests were changed to hide them. No prepared-data tests or GPU hardware
smoke were run here. Actual GMA time/image/Reset and HD4570 acceptance is pending.

The owner's ordinary standing and full fixed walk, with default dev logging and
the same settings, are sufficient for the next diagnostic comparison. No hotkey,
new runtime variable, extra A recording solely for a toggle, or renewed logging
calibration is required. If a useful time reduction appears, repeat it before
acceptance. If stream setters fall without a wall-time gain, investigate the
remaining conversion and draw/SWVP/pixel costs with a controlled standalone
benchmark rather than treating fewer calls as proof of higher FPS.

## Stream binding result and combined candidate, 2026-11-21

The owner supplied `profile-20261121-080627Z.hzperf` (standing),
`profile-20261121-080941Z.hzperf` (walk) and `latest (13).log`. The startup log
confirms clean `27cfa36de122bcee9b97a2cb7e5b168838466fbd`, stream cache enabled,
the same GMA3150 Chell 1.8b HAL SWVP and 1024×600 RGB565. Complete native
windows inside the recordings cover 5354 standing and 1700 walk frames, with
zero aborted frames and zero recorded COM failures.

| Recorded build | Standing FPS | Walk FPS | Walk DX9 ms/frame | Walk dynamic native ms/frame | Walk slowest 1% mean ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `fc813ed9fe` reference, log on | 40.762 | 11.308 | 63.131 | 13.661 | 221.711 |
| `a974320ab6` entity staging | 35.340 | 11.529 | 61.787 | 13.433 | 218.829 |
| `27cfa36de1` stream binding reuse | 37.877 | 11.249 | 63.193 | 14.366 | 211.645 |

`27cfa36de1` sent 4 of 43 standing solid stream requests, 1 of 26 standing
translucent requests, 44.78 of 286.35 walk solid requests and 1.25 of 143.31
walk dynamic requests per frame. The measured reduction in actual calls is
84% for walk solid and 99% for walk dynamic. Standing solid/translucent retain
24624/20108 requested vertices and 43/26 draws across all three builds. Walk
solid stays near 86.6–87.0k requested vertices and 32.7–33.0 ms in native
windows. Walk dynamic draws and texture binds are higher in the latest run
(143 against 114 in the staging run), despite similar vertex volumes. The
latest dynamic submit span is 9.19 ms/frame against 8.09 in the staging run,
and conversion is 4.82 against 4.89. These elapsed measurements include waits.
Differences in work between runs prevent attributing the time changes to the
two setters and upload strategies alone. The walk percentile buckets agree,
while its slowest 1% mean is 3.3% lower than the staging run.

The staging rollback made the stream comparison independent. Its +1.95% walk
FPS result remains a small measured improvement, with a 96% reduction in VB
locks and no regression attributed to staging. Standing FPS varied across
captures that performed zero staged entity groups. Each individual trial has
one logged capture per scene, so a repeatable frame time gain is still open.

The owner approved measuring individual changes before combining them. The
next dev SWVP build restores the tested entity staging path on top of stream
binding reuse. It keeps the same 65532-vertex maximum reservation, phase and
material order, tight `NumVertices`, fallback and device loss handling as the
staging run. Its staged draws use the same binding cache as other draws. They
consume their frame-local token before glint or another upload. Both policies
are chosen at startup through the existing dev feature and SWVP caps. The log
records both policies, staged groups, fallbacks and binding calls. The earlier
hotkey is omitted. Compact hardware VS2, asset inputs and presentation settings
follow the existing paths.

Use the existing three recordings as references for a combined walk and
standing run with default dev diagnostics. Walk VB locks and actual stream
binds should fall together while requested vertices and draws track scene
workload. Compare renderer and pass wall time and the slowest 1% frames before
making a keep or revert decision. GMA image and device lifecycle checks and
HD4570 smoke for the combined build are pending.

The combined candidate passed 31 diagnostic D3D9 CPU tests, including the
restored indexed range test and the stream binding coherence test. D3D9 Clippy
passed with warnings denied on Linux and Win7 x64. The Win7 x64 dev renderer
compiled with its existing `NativePack: Send` warning. Module formatting, 15
import policy tests, layers, public tree and repository hygiene also passed.

## Package validation for a2766b3517

Executable source `a2766b3517bebd7147e11623cdefbec4ee0a46de` combines the two
individually measured changes. Both jobs of
[Win7 run 44884858572](https://github.com/Mamsikas/horizon-legacy/actions/runs/44884858572)
passed pinned build-std and ThinLTO compilation, client and COM ABI import audits,
29 ordinary D3D9 CPU tests and 15 import policy tests per architecture.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14700117916](https://github.com/Mamsikas/horizon-legacy/actions/runs/44884858572/artifacts/14700117916) | `b1075f5609289924f8469fa82e305c9268e6c671b5686596e49f073083bb3643` |
| x86 | [14700500331](https://github.com/Mamsikas/horizon-legacy/actions/runs/44884858572/artifacts/14700500331) | `8b39b5b1ec1905ec05cd54ef5a5a80fb27639f2e3cccf9ddf0e78b742aa03dbe` |

The API digests match the CI upload logs. The package carries internal
`SHA256SUMS` and `build-info.txt` for the executable and its provenance.

The ordinary Win7 x64 renderer also compiled locally with the existing
`NativePack: Send` warning. The full `pr_ready --quick` check remains red
with the previously recorded workspace fmt, Clippy and Python issues and
32 modern/wgpu renderer failures. It reports 2690 Rust tests passed and ten
doc tests passed. The focused DX9 tests and the Win7 package workflow passed.

Use this combined dev build for the next standing and walk recordings. Both
paths are selected automatically on software VP. The existing reference
and individual captures supply comparison data. A GMA timing, image and
lifecycle result for the combined build and an HD4570 smoke remain pending.

## Combined GMA measurements and the standing slowdown, 2026-11-21

The owner supplied `profile-20261121-090522Z.hzperf` (standing),
`profile-20261121-090813Z.hzperf` (walk) and `latest (14).log`. The log identifies
clean `a2766b3517bebd7147e11623cdefbec4ee0a46de`, GMA3150 Chell 1.8b HAL SWVP,
1024×600 RGB565 and both dev policies enabled. Complete diagnostic windows cover
4,202 standing frames and 1,698 walk frames without an abort or recorded COM
failure. These new captures have the client side only.

| Scene | Frames / seconds | FPS | Frame p50 / p95 / p99 buckets (ms) | Slowest 1% mean (ms) | DX9 wall (ms/frame) |
| --- | ---: | ---: | --- | ---: | ---: |
| Standing | 4,454 / 121.416 | 36.684 | [25,30) / [30,40) / [40,50) | 67.294 | 22.258 |
| Walk | 1,775 / 152.048 | 11.674 | [75,100) / [100,150) / [150,250) | 179.664 | 60.824 |

Walk dynamic draws average 116.82 with 8,461 requested vertices per frame.
Actual VB locks and stream binds fall to 4.32 and 1.13 per frame. Both reductions
appear together in the combined build. Native dynamic entity time is 13.437 ms
per frame, close to the staging-only result of 13.433 ms. Compared with the
logged reference, FPS is 3.2% higher and the slowest 1% mean is 19.0% lower in
this recording. The 115–120 s route interval still averages 45.11 ms for the
renderer `entities` span (54.56 ms on the logged reference). Its dynamic world
subspans include 12.49 ms of conversion and 23.93 ms of submit wall time. These
samples support keeping both experiments together on `dx9-dev` for now.
Repeatability, image/lifecycle validation and HD4570 smoke remain open.

### Standing

| Metric | 30–85 s | 90–110 s |
| --- | ---: | ---: |
| FPS | 31.95 | 43.40 |
| Renderer wall (ms/frame) | 25.66 | 18.73 |
| Solid / translucent wall (ms/frame) | 11.73 / 9.35 | 8.35 / 6.82 |
| Present wall (ms/frame) | 0.69 | 0.51 |
| Process CPU (logical cores) | 1.89 | 1.26 |
| System CPU (logical cores) | 1.99 | 1.36 |
| Render thread CPU (% of one logical CPU) | 80.8 | 97.8 |

The two terrain passes send 43 and 26 draws with 24,624 and 20,108 summed
`NumVertices` per frame throughout all 23 complete windows. Their per-frame
COM counter signatures agree. The solid plan is reused, there are no terrain
buffer uploads, and entity staging processes zero groups. The slowdown adds
about 6.9 ms of renderer wall time per frame while render-thread CPU per unit
wall time falls. Independent CPU windows put the increase on other Horizon
process threads at roughly 0.8 of a logical CPU. That is an estimate on the
N455's one physical core with SMT. DX9 spans include driver and scheduling time.

A similar minute-long saturation interval occurred on the `fc813ed9fe`
reference with `HORIZON_D3D9_LOG_STATS=0`. The baseline dev log also has a 29 FPS
frozen standing window before the recording starts. Across the reference and
three candidates, the sustained episode starts roughly 44–49 seconds after the
freeze message in recordings that contain it. These observations rule out a
requirement for the new submission policies, DX9 logging, or active capture
for the slowdowns. The identity of the busy thread and the trigger are open.
DX9 runtime or driver work on another thread is still possible.

The client capture also shows separate 49–58 ms `control` spikes near its
10-second memory snapshots. `poll_profile` collects the memory report and can
wait for the integrated server. This upstream capture overhead accounts for
individual spikes. For the sustained slowdown, existing Windows captures have
no per-thread CPU samples, server spans or GPU timestamps. A single standing
trace with both `/profiler` sides and external process/thread CPU deltas can
correlate the additional work with the server and renderer on the same EXE.
No rendering or game behavior is changed for this diagnosis.

## Static block-entity buffer experiment

On the combined-build route, complete log windows near 115–125 s put dynamic
entities at 29–35 ms/frame and static block entities at 8–9.3 ms/frame. The
static pass repeatedly uploads up to 302 KiB of converted vertices per frame.
Dynamic draws are still small and texture-heavy, with 341 draws and 340 actual
texture binds per frame in one heavy window. Static reuse is a separate test
that can save conversion and uploads without regrouping those blended draws.

The dev SWVP path retains one immutable system-memory VB for a supported
visible section. It runs the same entity conversion and atlas clipping on a
cache miss, and keeps the original ordered page/state ranges. On a hit it
uses the current transform, lightmap, filtering and fog. The first trial covers
plain block-entity quads (low overlay bits zero). Sections with other overlays
take the existing transient path. The same INDEX16 quad buffer is reused and
each draw's `NumVertices` stays as tight as before. Static cache hits can incur
a stream bind per section where the transient path shares a VB across sections.

The existing published catalog revision gates pruning of unloaded or changed
sections. Each entry also checks its section revision. Cache storage belongs to
the renderer and is cleared on world clear, device Reset, atlas tile-presence
changes and Nether lighting mode changes. Pack reload constructs a new
renderer. Current atlas pixels and lightmap updates still reach existing
ranges. Allocation failure or exhausted budget falls back to existing draws.
The cache holds at most 256 entries, with vertex and range payload bounded by
the lesser of 8 MiB and one eighth of the existing mesh budget. Cache uploads
are limited to four section builds and 512 KiB per frame. Builds reuse the
existing entity staging scratch. Hits keep no CPU vertex copy besides D3D9's
system-memory VB. The hardware VS2 path continues to use the previous renderer.

Compare the next route with `a2766b3517`. Use `StaticEntities` draw, lock, bind
and byte counters, `d3d9_static_entity_build` and `d3d9_static_entity_submit`
spans, and the hit/miss/fallback totals in `D3D9 static entity cache`. Track
first encounters and stationary reuse, plus changed models, block lighting,
unload/reload, resource pack and resize/Reset. Capture standing on the same
build with both profiler sides and the separate thread CPU utility. The standing
probe can be analyzed independently of the static experiment because the
reference standing scene has no material static-entity draws.

## Package validation for 1c7f544842

Source `1c7f54484286a4b3e907191a24928c8b39aeb56e` was checked out by both jobs of
[Win7 run 44892116375](https://github.com/Mamsikas/horizon-legacy/actions/runs/44892116375).
Pinned build-std/ThinLTO packaging, the client and COM probe import audits,
the 15 import-policy tests and 29 CPU DX9 tests passed for both targets.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14702678479](https://github.com/Mamsikas/horizon-legacy/actions/runs/44892116375/artifacts/14702678479) | `4b40effe28db72671b05666dea9582bf99d6020322a3f32f44e36c7e00759d57` |
| x86 | [14702859381](https://github.com/Mamsikas/horizon-legacy/actions/runs/44892116375/artifacts/14702859381) | `2bcfdb3b37b8d95bff81d9cf09705dd512b572b8769b6f491cb26f8cd1413386` |

GitHub's artifact digests agree with the upload job logs. The packages include
`build-info.txt` and `SHA256SUMS` for the tested executable. The renderer
also passed local optimized Win7 x64/x86 compile checks with and without dev
diagnostics and a Win7 x64 test compile. The local DX9 diagnostic suite passed
31 CPU tests. The full `pr_ready --quick` remains red on the previous Python,
format and Clippy checks and the same 32 modern wgpu tests. Runtime cache
reuse, visuals and Reset still need the GMA test. HD4570 hardware smoke is open.

For interpreting the existing combined reference, both logged routes contain
a common 0–150 s interval. The combined run draws 54 more frames there, 34 of
them in the first 20 s. From 20–150 s the reference and combined averages
are 11.61 and 11.76 FPS. The 100–125 s interval is 8.48 and 8.96 FPS, with
entity draw wall time of 36.12 and 33.39 ms/frame. Early long stalls contribute
to the difference in the capture-wide slowest 1% mean. Use the stage and
upload counters alongside route FPS to evaluate this separate experiment.

## GMA static-cache result and entity pipeline, 2026-11-21

The owner recorded `profile-20261121-111352Z.hzperf` (walk),
`profile-20261121-111105Z.hzperf` (standing with the integrated server),
`latest (15).log` and a standing `GetThreadTimes` CSV. The log identifies clean
`1c7f54484286a4b3e907191a24928c8b39aeb56e` on GMA3150 HAL SWVP. Use
`a2766b3517bebd7147e11623cdefbec4ee0a46de` as the static-cache reference.

| Walk metric | Reference | Static cache |
| --- | ---: | ---: |
| FPS, whole recording | 11.674 | 11.605 |
| DX9 wall, ms/frame | 60.824 | 61.213 |
| Slowest 1% mean, ms | 179.664 | 235.894 |
| Static pass wall, ms/frame | 2.173 | 1.071 |
| Static pass index draws/frame | 4.52 | 4.60 |
| Static pass vertex locks/frame | 4.52 | 0.11 |
| Static pass vertex uploads, KiB/frame | 63.27 | 1.56 |
| Dynamic pass wall, ms/frame | 13.437 | 14.338 |
| Dynamic pass index draws/frame | 116.82 | 144.56 |

The native comparisons use complete log windows (1,698 and 1,646 frames).
The new walk has 1,759 frames in 151.568 s. The p50/p95/p99 frame buckets are
still [75,100), [100,150) and [150,250) ms. Cache reuse cuts the measured static
pass roughly in half at comparable vertex/draw counts. The reported retained
payload peaks at 378,496 bytes. Whole-route FPS and frame tail do not establish
a performance gain. The 0–20 s block averages 8.90 versus 10.95 FPS, with
several of the new worst frames near 10–11 s including long `tick` and network
work. The 20–150 s block averages 12.01 versus 11.76 FPS. The 100–125 s block
averages 8.84 versus 8.96, and 115–120 s `entities` is 55.01 vs 45.11 ms/frame.
These are route-time matches, with different work between runs.

The heaviest native dynamic window ends near 18:15:54 local time. It has
53.93 ms/frame, 678.10 indexed draws and 678.59 `SetTexture` calls per frame.
The stream cache sends one stream bind per frame there. Render, sampler and
texture-stage cache probes total about 26.7k/frame, though actual setters for
these three groups total roughly 29/frame. Earlier staging and the static cache
target different work. The dynamic structure now worth measuring is ordered
material runs and texture page locality.

In pinned upstream `df50a07e73accd45b6af17905ede4d5478e9fc48`, `EntityBatch`
reuses its CPU allocations, packs ordered runs into a common vertex buffer,
and draws the ordinary material with the same bound 2D entity atlas and
lightmap. A scene without prepared models can draw that material in one indexed
call. Prepared models and special passes have their own ranges. Static block
entities reuse revisioned per-section buffers. The vertex shader applies face
lighting, and the GPU poses supported models when the relevant path is enabled.
GMA has a 2048×2048 texture limit and uses FFP software VP, so the DX9 version
needs a physical page mapping and preserves its current alpha and phase order.
Measure the HUD- and sprite-page working sets and adjacent same-state intervals.
A compact 2D atlas for frequently used dynamic tiles could merge such intervals
without permuting vertices. Tile padding, pixels, sampling, texture updates and
fallback are part of that experiment. The data do not yet give a draw-count
forecast for any layout.

### Standing CPU attribution

| Recording interval | FPS | Process CPU (logical cores) | Window thread | TID 2436 | Thread started in d3d9.dll |
| --- | ---: | ---: | ---: | ---: | ---: |
| 15–25 s | 42.10 | 1.251 | 0.952 | 0 | 0.251 |
| 30–80 s | 29.44 | 1.902 | 0.750 | 0.837 | 0.167 |
| 95–105 s | 42.10 | 1.248 | 0.959 | 0 | 0.243 |

Only complete CPU sample intervals enter this table. The measured thread sum
accounts for 1.899 of the 1.902 process CPU cores on the slow plateau. The probe
uses roughly 0.008 logical cores there. TID 2436 starts in `horizon-client.exe`
at the same generic entry RVA as multiple other Rust threads, so the active
function remains unknown. The integrated server stays at 20 TPS and its tick
spans show no comparable sustained increase. Terrain and entity submissions
stay stable, DX9 staging is idle, and its compaction total is unchanged. Prior
builds showed the plateau with DX9 logging disabled. The new trace localizes
the contention to another client-process thread without proving its call stack.

### Block-entity visibility and cache invalidation

Terrain uses `in_view_distance` around the camera's column with a one-column
margin per axis. Resident columns and block-entity visibility have separate
life cycles. Both renderers get the same live block-state filter and each
renderer keeps the coarse frustum and 64/256 block reach checks for block
entities. A model beyond two nominal chunks can therefore still come from a
loaded column. The captures do not contain the coordinates and draw identity
for the reported object. They cannot distinguish that case from a stale model.

DX9's column removal now advances the catalog revision when it removes a list
of block entities, so the shared catalog and DX9 cache can release obsolete
snapshots. The DX9 adapter also honors the existing piston-position invalidation
hook. It removes the named entry and advances its section's block-entity
revision while the terrain mesh revision stays valid for its worker and arena.
That closes a demonstrable stale-snapshot path when another block entity in the
section keeps the section visible before the remesh. The visibility radius and
terrain geometry follow the existing rules. Win7 x64 with test compilation and
the Win7 x86 optimized renderer check passed. Movement and unload smoke still
require hardware.

## Win7 packages for 2129b7999a

Both jobs of [Win7 run 44899838360](https://github.com/Mamsikas/horizon-legacy/actions/runs/44899838360)
packaged source `2129b7999aa35922cacbcc2cd6c395e5197499c4` with the existing
build-std/ThinLTO profile. The import audit, 15 import-policy tests and 29 DX9
CPU tests passed on both architecture jobs. GitHub ZIP digests match the job
logs. The block-entity regression test was compiled in the local Win7 x64
renderer test check. The movement and unload behavior still needs a GMA smoke.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14706330886](https://github.com/Mamsikas/horizon-legacy/actions/runs/44899838360/artifacts/14706330886) | `f320a4285ddf4d9b8f8b49d2ad658768b386b3b5508201912b761a4f9ec87bc4` |
| x86 | [14705399052](https://github.com/Mamsikas/horizon-legacy/actions/runs/44899838360/artifacts/14705399052) | `6684d42f503043b0337f53594b115e3ada1ef10cbbfdb0e2a96c4375ef6bf72d` |

## Dynamic entity atlas, 2026-11-21

The updated GMA recordings identify clean
`2129b7999aa35922cacbcc2cd6c395e5197499c4` through the native log.
`profile-20261121-121057Z` recorded 1,825 walk frames in 152.900 s.
`profile-20261121-120822Z` recorded 4,409 standing frames in 121.106 s.
The profiles contain client spans and frame histograms. GPU timestamps and
sampled CPU stacks are absent. The native log's complete windows cover
1,742 walk and 4,179 standing frames with zero aborted frames or tracked
COM failures.

| GMA walk metric | `1c7f544842` | `2129b7999a` |
| --- | ---: | ---: |
| FPS, full capture | 11.605 | 11.936 |
| Renderer wall, ms/frame | 61.213 | 59.258 |
| Slowest 1% mean, ms | 235.894 | 219.586 |
| Solid terrain wall, ms/frame | 32.448 | 32.393 |
| Dynamic entity pass wall, ms/frame | 14.338 | 12.507 |
| Dynamic indexed draws/frame | 144.56 | 94.95 |
| Dynamic SetTexture calls/frame | 144.20 | 94.58 |
| Dynamic indexed NumVertices sum/frame | 8,188 | 8,390 |
| Static entity pass wall, ms/frame | 1.071 | 1.082 |

The native dynamic/static rows use complete log windows. Both walk
histograms give p50/p95/p99 bounds of [75,100), [100,150) and [150,250) ms.
The time-matched 20–150 s segments average 12.01 and 12.28 FPS.
At 115–120 s, the aggregate client `entities` span averages 55.01 and 36.54
ms/frame. That span includes early dynamic and static work. Its
dynamic submit lap falls from 8.94 to 7.03 ms/frame in the full capture.
The heaviest complete dynamic window in each run falls from 53.93 to 34.40
ms/frame, 678 to 291 draws and 679 to 292 texture calls at 24.6k and 23.4k
submitted vertices. The static path changed in this build. Its measured
cost is stable, so the change in dynamic submission needs separate
attribution. The two runs show how strongly route time can respond to
packet fragmentation at comparable geometry volume.

Standing averages 36.406 FPS with a 50.533 ms slowest-1% mean. At 15–25,
30–80 and 95–105 s the latest FPS is 43.2, 31.2 and 43.1. Process CPU is
1.274, 1.883 and 1.231 logical CPUs. Solid and translucent keep 43 and 26
indexed draws/frame and 24,624 and 20,084 submitted vertices/frame across
complete windows. Dynamic and static entity draws are zero. The earlier
thread CPU capture identifies one additional busy thread during this
plateau. The executing stack on that thread remains open. Win7 requires
an external stack capture because the built-in sampling profiler is Linux
only. A short Very Sleepy capture during the plateau can be resolved
against the matching build's module bases and COFF symbols.

At upstream `f037744a79f9982c47876f49c5a3067279f88706`, 370 commits beyond
the integrated source, terrain view distance, block-entity range/frustum
selection and particle geometry still use separate filters. The
block-entity and terrain range functions and the shared particle geometry
function give identical source hashes at the two revisions. The changes
to item frames in this range concern the break hook. An object drawn beyond
the terrain boundary can still come from a live entity or resident column.
The screenshot shows this boundary, while actual column unload requires a
position and lifecycle trace.

The `dx9-dev` atlas candidate is
`b1a03b1588a347542cd4a40ae0802613d6e7c898`. Upstream wgpu already shares a
single 2D texture and large indexed material runs for ordinary entities.
The DX9 change reuses its own virtual atlas texels, tile padding, mapping
and ordered quad stream. A qualifying dev SWVP pass has at least 16 adjacent
same-state splits caused by shared-atlas pages. Later dynamic passes try
one extra 2048-square managed texture if its 16 MiB fits the budget and
caps. A 128px tile with gutters allows 225 slots. Tile refreshes feed both
placements from the same source. The separate layout keeps static and HUD
UVs valid. Sprite and foil order, alpha/depth, the vertex payload and shader
paths follow their existing rules. Setup needs a temporary 16 MiB blank
image for the new texture. The extra page and its bounded tile metadata
are retired on capacity, resource allocation failure or budget pressure.
Device loss uses the existing recovery and pending-patch retry. Placement
failure remaps the pass before drawing it.

The new log reports ordinary, sprite and foil ranges plus adjacent page
breaks and active compact tiles. Compare the new walk against `2129b7999a`,
especially the 100–125 s segment. Use actual dynamic indexed draws,
texture calls, NumVertices and submit wall. Check the first atlas fill
for a frame-time spike. The CPU test covers exact tile seam coordinates,
a patch queued for both layouts and deterministic fallback on a full page.
Visual acceptance includes player skins, signs, particles and glint, followed
by resize, resource reload, GMA timing and HD4570 hardware smoke.

[Win7 package run 44905517691](https://github.com/Mamsikas/horizon-legacy/actions/runs/44905517691)
passed the build and import audit, import-policy tests and the CPU resource
and embedded SM2 checks for both targets. The ZIPs contain build metadata
and executable checksums.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14708930300](https://github.com/Mamsikas/horizon-legacy/actions/runs/44905517691/artifacts/14708930300) | `0a18ba47fa9530eafdaeb9e99a531bdb228c698d7b0922f1f7314651fba93eb5` |
| x86 | [14708935101](https://github.com/Mamsikas/horizon-legacy/actions/runs/44905517691/artifacts/14708935101) | `cf8dc5fce08bd4a51a3b2232b6f505d8f268d15b2124b1d329b710c5b9207573` |

## Atlas capacity result and standing cause, 2026-11-22

The owner re-ran the previous build before the new build on the same route.
`walk_previous.hzperf` has 1,798 frames in 152.836 s. `walk.hzperf` has
1,767 in 150.775 s. The rotated log identifies the new capture as clean
`b1a03b1588a347542cd4a40ae0802613d6e7c898` on Win7 x64, Chell 1.8b,
GMA3150 HAL SWVP. The older capture's build comes from the owner.
Neither capture embeds a commit. Both frame histograms give p50/p95/p99
bounds of [75,100), [100,150) and [150,250) ms.

| GMA walk metric | Previous build | Initial compact page |
| --- | ---: | ---: |
| FPS, full capture | 11.764 | 11.719 |
| DX9 renderer wall, ms/frame | 61.038 | 60.189 |
| Entities span wall, ms/frame | 14.752 | 13.336 |
| Slowest 1% mean frame time, ms | 198.30 | 245.45 |
| 20–55 s FPS | 11.686 | 12.343 |
| 20–55 s DX9 renderer wall, ms/frame | 60.115 | 54.299 |
| 20–55 s dynamic entity submit, ms/frame | 9.722 | 4.632 |
| 115–120 s FPS | 8.8 | 7.6 |
| 115–120 s entities span wall, ms/frame | 42.621 | 55.897 |

The compact texture enabled 14.8 s before the capture after 17 adjacent
same-state page breaks. It had 214 of its 225 padded tile slots at 51.2 s
and reached capacity at 57.2 s. The remaining route used the shared atlas.
The late block exercised the ordinary submit path. Its page assignments
can still differ from a walk that used the shared atlas from the start.
In the new log's complete windows before exhaustion, the dynamic pass makes 10.11
indexed draws and 8.74 texture calls/frame at 8,784 indexed vertices/frame.
Complete windows after exhaustion make 156.60 and 156.22 at 8,066 vertices.
The scene changes across those groups. The log shows 838 compact passes
including warm-up, zero sprite batches during the recorded walk, and zero
aborted frames in the 1,712 frames covered by complete log windows.
The layout adds useful coverage while active. The full-route result and
frame-time tail fail the current acceptance criteria.

The follow-up keeps one managed 2048-square A8R8G8B8 texture. This is
16 MiB of texture payload and the tested device's largest single page.
With 130px padded cells, 1024-square fits 49 tiles and 2048-square fits
225. The 16 MiB describes the optional resource size. The renderer keeps
its existing advisory total texture budget and releases the page under
pressure. Slots absent from both the current and previous frame can now
be reassigned to new tiles, oldest use first. Every logical tile that
cannot be admitted is mapped through the shared layout in polygon order.
The admission budget is 512 KiB/frame across both dynamic phases, or up
to seven 130px cells. Existing dirty tile updates and the one-time
resource initialization are separate. Geometry, filtering and draw
state keep their existing order. Only a resource failure remaps the
entire pass. Device loss still uses the existing retry path.

The updated native log adds recycled slots and compact placement misses.
It counts repeated tile uses in the latter, so it is not a distinct-tile
count. Check that compact passes continue after 57 s and compare draw,
texture, upload, whole-route tail and visual results on GMA. CPU tests
cover both layouts at a tile seam, dirty updates, main-atlas fallback,
current/previous-frame protection and removal of a recycled tile's
stale upload. The HD4570 production path still follows its own caps.
No new hardware speedup is claimed for the recycling candidate.

### Standing root cause

In `standing_vs.hzperf`, the external stack profiler process ran from
24.8 to 70.3 s. At 30–55 s the game falls to 4.16 FPS, with about one
logical CPU consumed outside Horizon. At 75–80 s after the profiler the
game is still around 30.4 FPS with roughly 1.91 logical CPUs spent in
Horizon on the plateau. At 90–105 s it runs 43.8 FPS at 1.24 logical CPUs.
Very Sleepy samples all threads by suspension and stack walking. Its
10% rate controls the pause between scans. Its overhead on N455 makes
the profiled frame times unsuitable for a normal benchmark.

The 35.084 s stack file contains 4,321 samples. A thread whose root is
`VanillaTerrain::search_rings_behind` has weighted stacks in
`RingSearch::find`, climate/biome sampling and Perlin noise for about
87.8% of its thread sample weight. The remaining stacks for that worker
show its sleep loop. The DX9 compactor's sampled stack is a channel wait.
These are weighted snapshots and the format has no per-thread IDs.
The result identifies the background calculation of stronghold positions
that matches the prolonged CPU plateau from the earlier thread accounting.
The worker runs outside world ticks and may start after a quiet generation
interval, or after 60 s from creating the terrain context. Freezing world
ticks does not stop it. It is shared world generation, outside the DX9
work in this fork.

### Win7 packages for tile recycling

[Run 45006402367](https://github.com/Mamsikas/horizon-legacy/actions/runs/45006402367)
built clean `f75bb8c4002e709029fd4f4ea04d8f7736e06d61` for both targets.
The Win7 import audit, import-policy tests and CPU resource/embedded SM2
checks passed. Local renderer compile checks passed on both targets with
and without dev instrumentation, including the x64 test compile. Both
atlas tests passed in the CPU harness. A synthetic 400-tile route also
stayed on one page after filling 225 slots and within seven new tiles
per frame, with no COM work in the harness.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14748477272](https://github.com/Mamsikas/horizon-legacy/actions/runs/45006402367/artifacts/14748477272) | `2accc7537f9c747fb34a4458f593d8b549eeb27a056b72f3450ad6b3f615f022` |
| x86 | [14748666368](https://github.com/Mamsikas/horizon-legacy/actions/runs/45006402367/artifacts/14748666368) | `a8b15e033b5deacb26100de626b61b901e83b60ce18510241fe4bb1299051e1a` |

## GMA tile reuse and first atlas fill, 2026-11-22

`profile-20261122-094047Z.hzperf` contains 2,041 frames in 156.578 s.
The accompanying log identifies clean
`f75bb8c4002e709029fd4f4ea04d8f7736e06d61`, Chell 1.8b and GMA3150
HAL SWVP on Win7 x64. The two earlier November 22 walks are the references.
The older recordings use the same route. Scene work can vary between runs.

| Walk metric | Shared atlas | Compact page without reuse | Compact page with reuse |
| --- | ---: | ---: | ---: |
| FPS, full capture | 11.764 | 11.719 | 13.035 |
| DX9 renderer wall, ms/frame | 61.038 | 60.189 | 53.690 |
| Entities wall, ms/frame | 14.752 | 13.336 | 9.831 |
| Dynamic entity submit, ms/frame | 8.457 | 7.690 | 4.202 |
| Frame p50 / p95 / p99, ms | 82.18 / 132.04 / 158.26 | 79.06 / 141.93 / 201.31 | 72.12 / 122.83 / 201.10 |
| Slowest 1% mean, ms | 198.30 | 245.45 | 258.40 |
| 100–125 s FPS | 9.08 | 8.72 | 11.12 |
| 115–120 s entities wall, ms/frame | 42.62 | 55.90 | 20.83 |

The p50/p95/p99 values use nearest rank. Slow frame events cover all
frames above 50 ms in these three captures. The event IDs are distinct and
the counts match every histogram bucket above the threshold. That allows
these percentiles to be resolved within the buckets.

The page activated near 2.7 s in the reuse run and stayed available
through the end. The last complete native log window has 225 occupied
slots, 2,197 compact passes and 28 recycled slots, with the first
recycling seen around 144 s. The working set grew more slowly in this run.
The 100–125 s result shows the value of retaining compact submission
before recycling was needed. Across complete native windows within this
section the no-reuse and reuse runs have 18,052 and 18,237 indexed
vertices/frame. They make 412.89 and 9.70 indexed draws/frame, 412.42 and
7.05 texture calls/frame, and spend 35.79 and 16.81 ms/frame in the native
dynamic entity pass. The texture write volume is 56.83 and 0.63
KiB/frame. No GPU timestamps were collected.

The native window ending around 7.7 s wrote 20.51 MiB in the dynamic
entity pass. The bytes account for the 16 MiB zero fill plus seventy
padded tile updates. One frame at 3.8 s has 116.8 ms in the dynamic submit
span. The window locates the first texture fill alongside that frame.
The exact time inside creation/clear needs its own span. The worst 1%
still needs work, including stalls elsewhere in the renderer and tick
path. The recycling candidate remains in dev for follow-up testing.

The next dev build clears the optional page directly in the managed
D3D9 texture lock. It retains the 2048-square page, format, transparent
initial bytes and padded tile placement. This removes the temporary
16 MiB allocation and its RGBA-to-BGRA pass. Driver creation, LockRect,
writes to the texture and the actual tile uploads still have costs.
Ordinary texture data and the existing fallback use the same write
rules as before. The `d3d9_entity_page_init` span measures creation
and clear on the one frame that allocates the page. The CPU byte test
guards tightly packed and padded locks. Use a new cold walk and its log
to measure this one-off change and check that steady-state coverage
and the heavy section remain comparable.

### Win7 packages for direct page initialization

[Run 45009656070](https://github.com/Mamsikas/horizon-legacy/actions/runs/45009656070)
built `39dd48f04f7fe560847ccaae56cafc5503a0b2e2` for Win7 x64 and x86.
Import audits, policy tests and CPU resource and embedded SM2 checks
passed. Local Win7 renderer compile checks passed in both ordinary
and dev modes on both targets. The x64 check included the DX9 locked
row test target. That test was also run with a CPU buffer for tight and
padded pitch. Hardware timing for the direct clear remains pending.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14750265428](https://github.com/Mamsikas/horizon-legacy/actions/runs/45009656070/artifacts/14750265428) | `706d6b8d9abc994bfd9e7ea0db5d0894a39913e91b0260812535484bbf9f7fc0` |
| x86 | [14750130891](https://github.com/Mamsikas/horizon-legacy/actions/runs/45009656070/artifacts/14750130891) | `c9d09a784fdf35a48363144da51bf3240d6ab5c80678ba8715d02d6515ea9c64` |

## GMA direct-clear captures and solid terrain priority, 2026-11-22

`walk (2).hzperf`, `standing (2).hzperf` and `latest (18).log` identify the
clean `39dd48f04f7fe560847ccaae56cafc5503a0b2e2` build on Chell 1.8b,
GMA3150 HAL software VP, Win7 x64, 1024×600 and RGB565. Walk has 1,915
frames over 150.876 s. The standing control has 4,435 frames over 122.611 s.

| Walk metric | Shared entity atlas | Compact page with reuse | Direct clear with reuse |
| --- | ---: | ---: | ---: |
| FPS | 11.764 | 13.035 | 12.693 |
| DX9 renderer, ms/frame | 61.038 | 53.690 | 54.790 |
| Solid, ms/frame | 32.182 | 31.251 | 31.909 |
| Entities, ms/frame | 14.752 | 9.831 | 9.492 |
| Dynamic conversion / submit, ms/frame | — / 8.457 | 4.129 / 4.202 | 4.407 / 4.038 |
| Frame p50 / p95 / p99, ms | 82.18 / 132.04 / 158.26 | 72.12 / 122.83 / 201.10 | 73.69 / 126.98 / 191.69 |
| Slowest 1% mean, ms | 198.30 | 258.40 | 236.74 |
| 100–125 s FPS | 9.08 | 11.12 | 10.64 |

The compact page activated 10.5 s before the new walk and reached 225
slots. The initialization span falls outside the capture. The walk
confirms the page stayed active after direct initialization. Its steady
state and mixed differences against the reuse run give no timing for
the one-off clear. The USHORT indexed draw counts and primitive bounds
come from 29 complete native log windows over 1,853 walk frames and 23
windows over 4,130 standing frames. All selected windows have zero
aborted frames and zero recorded failures. There are no GPU timestamps.

| Scene / native pass | Wall ms/frame | Indexed draws/frame | Sum NumVertices/frame | SetStreamSource/frame | SetTexture/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Walk solid | 31.776 | 285.97 | 86,185 | 45.06 | 5.05 |
| Walk translucent | 3.429 | 18.45 | 9,884 | 9.87 | 13.71 |
| Walk dynamic entities | 8.887 | 6.00 | 8,602 | 1.11 | 4.75 |
| Walk static entities | 1.035 | 4.65 | 2,098 | 4.37 | 2.25 |
| Standing solid | 10.694 | 44.00 | 24,624 | 4.00 | 2.00 |
| Standing translucent | 8.387 | 26.00 | 20,084 | 0.00 | 23.00 |

Native pass boundaries differ slightly from the capture spans. In the
capture every 5 s walk interval has more wall time in solid than in
entities. Entities reach an average of 27.72 ms in the 115–120 s interval.
An individual frame at 51.441 s has 82.93 ms of entities, including
78.41 ms of dynamic submit, with 33.52 ms of solid. Those peaks still
matter. Average solid is about 58% of DX9 wall. The regular path builds
no index buffers in these windows, so the improvement target is the
calls or their vertex and pixel workload. Time in the pass includes waits.

Standing averages 36.171 FPS against 36.406 in the earlier logged control.
The new 30–80 s interval averages 31.32 FPS, followed by 43.73 FPS from
90–105 s. The older control averages about 31 and 43 FPS in those phases.
Both have p50/p95/p99 bounds of [25,30), [30,40) and [40,50) ms. The new
slowest 1% mean is 69.04 ms versus 50.53 ms. The longest burst around
84.3 s is in solid and translucent at the same submitted geometry
counts. The entity page was absent throughout standing. The cause of
this short burst needs separate evidence from the previously sampled
worldgen plateau.

The integrated Horizon wgpu path and upstream `f037744a79f9982c47876f49c5a3067279f88706`
reuse an entity stream partitioned by material. `EntityBatch::update`
copies material runs into that stream, and the ordinary wgpu run goes
through one indexed draw when there are no prepared model draws. Static
block entities are cached by section revision. DX9 already borrows the
long material runs, shared texture page and static section cache. The
new route leaves several ms each in DX9 conversion and submission. It
supports focusing on terrain while preserving entity caching and order.
In `SectionLists::draw` wgpu binds a common VB/IB pair for a run and can
use indirect multidraw. The DX9 candidate uses the common binding and
tight indexed ranges supported by the existing HAL device.

### Dev SWVP dense solid windows

This experiment is active in dev SWVP. Each existing solid material,
atlas, arena and fog batch starts with its same canonical range list.
If the list repeats, the renderer tries a single immutable SYSTEMMEM
INDEX16 buffer for it. Windows keep the order of the original indices.
A joined window allows at most 32 vertices in each gap, 2,048 vertices
in its span, and 1/16 additional vertices over the referenced count.
Singletons keep their original bounds. The trial requires at least
three saved draws per buffer to cover up to two new `SetIndices` calls.
Sparse plans and failed optional IB allocations use the shared quad
indices. Device loss follows the existing recovery path.

Only the used indices are copied. Cache retention is limited to the
lesser of 4 MiB and 1/16 of the configured mesh budget, including draw
window metadata. Range copies reuse per-batch CPU vectors. Worker mesh
data, visibility, vertex buffers, cutout tests and fog classification
follow the same rules. An exact range change or inactive bucket drops
its cached buffer, invalid arena IDs are removed on terrain preparation
after Reset, and world and resource rebuilds clear the batch table. The
ordinary SWVP and HW VS2 paths keep their existing strategies.

`geometry.rs` builds and tests the ordered windows, `device.rs` submits
them with one IB binding, `submit_profile.rs` reports `solid_draws_saved`
and `solid_extra_vertices`, and `legacy/mesh.rs` with `legacy/frame.rs`
handles visibility-key and budget reuse. Native `Solid` names the
index upload bytes, `SetIndices` and actual draw and vertex counts. For
these counters the same-frame reference is `dip_ranges + solid_draws_saved`
and `dip_num_vertices - solid_extra_vertices`. That identifies whether
the experiment activates even when scene workload shifts. Reduction in
COM calls needs to pay for extra vertex processing and any IB uploads.
Compare the same walk and standing with the `39dd48f04f` captures and
review fog edges, foliage cutouts and resize. Visual tests, timing, and
smoke on GMA3150 and HD4570 require native hardware.

### Win7 packages for dense solid windows

[Run 45014529557](https://github.com/Mamsikas/horizon-legacy/actions/runs/45014529557) built
`31d02267b6eb8d2451e44fcd3699d6b7fe9a1f33` for both architectures. The
Win7 import audits, 15 import policy tests per architecture and CPU
resource and embedded SM2 checks passed. The local Win7 compile checks
covered ordinary and dev modes. The local CPU suites passed 33 tests
with diagnostics and 31 without them. The new tests preserve quad
order and tight sparse ranges and check the cap and byte-budget fallbacks.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [14752245486](https://github.com/Mamsikas/horizon-legacy/actions/runs/45014529557/artifacts/14752245486) | `4aa413ec6265ffb0cc282143732153b515348f5d5286e68f868263db017fac3f` |
| x86 | [14751064388](https://github.com/Mamsikas/horizon-legacy/actions/runs/45014529557/artifacts/14751064388) | `7fb8c7fc6942762c6692e7c38e50f17c5b85a6d18f7b9c25bf8a996b38e40be1` |

### GMA result and rollback

The log for `profile-20261122-112410Z.hzperf` (walk) and
`profile-20261122-112126Z.hzperf` (standing) identifies clean
`31d02267b6eb8d2451e44fcd3699d6b7fe9a1f33`, Chell 1.8b, HAL SWVP, Win7
x64 and 1024×600 RGB565. The unchanged `39dd48f04f` captures above serve
as the same-route reference. Wall times include driver waits.

| Capture metric | Reference | Dense windows |
| --- | ---: | ---: |
| Walk FPS | 12.693 | 12.514 |
| Walk DX9 wall, ms/frame | 54.790 | 55.667 |
| Walk solid wall, ms/frame | 31.909 | 32.487 |
| Walk frame p50 / p95 / p99, ms | 73.69 / 126.98 / 191.69 | 74.65 / 124.73 / 165.30 |
| Walk slowest 1% mean, ms | 236.74 | 218.54 |
| Standing FPS | 36.171 | 35.882 |
| Standing solid wall, ms/frame | 10.521 | 10.535 |
| Standing slowest 1% mean, ms | 69.04 | 88.24 |

The same-frame counters show 4.94 draws saved per walk frame from 286.60
original draws, 76.76 extra vertices in the advertised SWVP ranges and
2.24 `SetIndices` calls. The pass built 201 index buffers across 1,825
frames in 29 complete windows, about 3.30 KiB of index writes per frame.
Standing saved 6 of 44 draws, added 64 vertices and introduced 3 index
bindings per frame. There were no recorded COM failures. Frame tails
moved in both directions across the two scenes. Solid wall did not
improve and the owner saw no speedup, so the experiment was reverted.

Across the complete log windows the main thread used about 92.9% of
walk elapsed time (74 ms/frame), compared with 92.0% on the reference.
The sparse solid samples totaled 874 ms of thread execution in 904 ms
of wall time over 28 samples. Windows accounts CPU time in coarse ticks
here. Together these measurements support main-thread CPU pressure on
the one-core N455, including software VP, driver and general client
work. GPU time, rasterization cost and GPU queue stalls remain unmeasured.

## November 22 upstream sync and solid face bounds

The merge pins Horizon `10b9f3472770ed9307e3d92a509d753f94a03a42`,
564 upstream commits after `df50a07e73`. The first review used `45eeccded1`.
The latest pin adds eight commits after that review. The fork retains
its Windows 7 ABI and client distribution workflow.

Several measured upstream changes run on both renderer paths. `82e61665c4`
speeds construction of the solid/fluid `SectionMesh` and its face ranges.
`a32fc120ee` uses immediate section meshing for block edits. `0f0dea6114`
changes the shared streaming upload budget. `d939fd378d` reuses shared
chunk lookups, `e349aeccea` changes light import and propagation,
`e095541dc6` recycles incoming chunk decode scratch, and `ad406095d4` and
`b45d73de43` reduce shared particle and weather preparation. `0c2cff4f46`
updates the `Resident::walk` and occlusion structures that DX9 already
calls. Its `PageRuns` portion is specific to the wgpu renderer. Upstream's
FPS and memory results cover other machines and settings.

The unchanged-uniform and GPU animation work in `8e0b8ff5a5`, the wgpu
entity stream in `e0c1233a27`, the GPU arenas in `5fc0fdfdb9`, and
visibility buffers, compute culling and mesh shaders in `a27fee23ca` and
`45eeccded1` all have separate backend contracts. DX9 keeps its CPU
traversal and software-vertex HAL path.

The face-bound trial borrows the bounded sub-section rejection from
upstream meshlets. DX9 calculates the bounds of its existing seven solid
face groups once at section conversion, in the same region coordinates
sent to the device. That is at most 168 bytes of bounds per resident
solid section. Dev SWVP tests groups only on the edge of the frustum.
A group is rejected only if its expanded bound lies fully outside the
projection. Unknown bounds and cold sections keep their original draw
path. The exact visible group mask joins the existing solid plan stamp,
so camera motion restores a group as it re-enters. The cache uses the
same revisions and arena/Reset identity as before.

Alpha order, materials, visibility distance and all translucent geometry
keep their existing routes. This trial creates no new per-frame GPU
buffers or index writes. It is a separate commit from the integration
and visual fixes, so a comparison on GMA can measure it independently.
The dev log reports `solid_culled_buckets`; compare that with the real
`Solid` `dip_num_vertices`, draw counts and wall time. Check screen edges,
caves, cutouts and resize while holding the route and settings constant.

### Win7 build compatibility

The [first package run](https://github.com/Mamsikas/horizon-legacy/actions/runs/45034266810)
linked both clients and then failed their mandatory import audit. Upstream
`5115507c83` uses four Windows 10 CPU-set functions to reserve a physical
core for the server on machines with enough SMT cores. The Win7 target now
resolves the four functions together on demand. Without the full API the
OS keeps scheduling all threads under the existing affinity. The other
Windows target keeps using the SDK imports directly.

The import policy still rejects all four static and delay imports. The
audit also verifies the newly linked directory enumeration, volume,
processor group and ACL imports individually against Windows 7 or earlier
exports. There are no workflow changes.

### Win7 packages and GMA comparison

Both builds contain the upstream sync, the Win7 compatibility fix and the
DX9 visual corrections for lava, fire, honey and the mob hurt overlay.
The code for the terrain trial lives in `legacy/mesh/convert.rs` and
`legacy/mesh/compact.rs`, which calculate bounds during the existing
conversion. `legacy.rs` enables it for dev SWVP. `legacy/mesh.rs` owns
and accounts for the bounds. `legacy/solid_cache.rs` stores the mask
in its stamp and `legacy/frame.rs` skips the rejected packets.

The local x64 control A was built at
`52617f2717c17fd7d6edf2f88051df17c7914633` with source tree
`78404445c77c4154228fa7d2dd5e68eee597aa33`. Reproduce that tree by
cherry-picking `2203e06b145335af37ef6c4993bc14ed2b1dcad3` onto
`73b8ef27183adea3fea286223f677daff1ad1fb7` and run the standard Win7
client build with `WIN7_D3D9_DEV=1` for the detached checkout.

[Run 45149225385](https://github.com/Mamsikas/horizon-legacy/actions/runs/45149225385) built the downloadable
x64 control at `9b88f7f95204e777498c747ace0a2836f30bb2ff` from that identical tree.
The package passed the Win7 import audit and embedded SM2 checks.

[Run 45036840020](https://github.com/Mamsikas/horizon-legacy/actions/runs/45036840020)
built candidate B at `2203e06b145335af37ef6c4993bc14ed2b1dcad3` for
both architectures. Both jobs passed the executable import audit,
the 15 import-policy tests and the CPU resource and embedded SM2 checks.
The A archive passed the same executable audit and its internal SHA256
manifest was verified. Both use the pinned toolchain and the legacy
ThinLTO profile. Local D3D9 dev tests and the extracted CPU tests for
terrain alpha, honey ordering and frustum edges passed. FXC validated
both new hurt-overlay programs as PS2.

| Package | Archive | ZIP SHA256 |
| --- | --- | --- |
| A x64 | [14806701989](https://github.com/Mamsikas/horizon-legacy/actions/runs/45149225385/artifacts/14806701989) | `2d0aef4f4139930a9561641eb06cb7c6d8b093791a94adca537108651b6d28ed` |
| A x64 (local) | Local build | `04d8001fa3bf29c3d667f317fa2e2f67d35e7dca4ce61095cb945160a8e753c4` |
| B x64 | [14759944541](https://github.com/Mamsikas/horizon-legacy/actions/runs/45036840020/artifacts/14759944541) | `9068a4ccdf52d1930e5f527ec84652ba6b81231494ac29d46040fc8210934a4a` |
| B x86 | [14760517328](https://github.com/Mamsikas/horizon-legacy/actions/runs/45036840020/artifacts/14760517328) | `8db68603dec4ecde7fa90800186a42732740be753ddd35d5dd256e36d35aeec7` |

Use the same server route, window, quality and warmup for A and B. Keep
the default dev diagnostics and record the chat client profile and
`latest.log` for each build. Compare the solid draw and vertex totals
against renderer and frame times. Use standing as a regression control.
Native GMA3150 and HD4570 execution, visuals, Reset and timing await
hardware results. Review the four corrected effects and the terrain
at the window edges during the hardware smoke test.

### GMA face-bound result, 2026-11-23

The four captures and both logs identify clean `9b88f7f952` (A)
and `2203e06b14` (B) on GMA3150 with Chell 1.8b, HAL SWVP, PS2 and
1024×600 RGB565. The recorded settings match within each pair. The owner
confirmed lava, fire and the mob hurt overlay. Honey still differs
visually and is deferred to the translucent pass work.

| Metric | A | B |
| --- | ---: | ---: |
| Walk seconds / frames | 153.358 / 2147 | 150.108 / 2083 |
| Walk FPS | 14.000 | 13.877 |
| Walk DX9 wall, ms/frame | 53.369 | 53.580 |
| Walk solid wall, ms/frame | 31.754 | 31.327 |
| Walk frame p50 / p95 / p99, ms | 69.10 / 107.13 / 125.08 | 68.48 / 108.23 / 137.18 |
| Walk slowest 1% mean, ms | 179.36 | 188.77 |
| Standing FPS | 37.345 | 37.687 |
| Standing solid wall, ms/frame | 10.078 | 9.911 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [40,50) | [20,25) / [30,40) / [40,50) |
| Standing slowest 1% mean, ms | 57.69 | 53.89 |

Across 29 A and 28 B whole walk log windows, 2,049 and 1,964
frames respectively, solid submits fell from 283.50 to 266.16 indexed
draws/frame and from 85,881 to 82,274 advertised vertices/frame.
These numbers describe the actual submitted work in each run. The
camera and visible geometry differ between the route samples. Standing
has 23 whole log windows per build. Its counts were stable at 43 to
42 draws and 24,624 to 24,512 vertices. There were zero aborted frames
and zero recorded COM failures in these windows. GPU timestamps are
absent.

Over the common first 150 seconds of walk, FPS was 13.993 and 13.873.
Solid draw wall fell 31.569 → 31.321 ms/frame. The separate indices and
cold-draw stage rose 0.134 → 0.231 ms/frame. The last-frame log snapshots
reused the solid plan in 11/29 and 2/28 windows respectively. Camera
motion can change the group mask and rebuild a plan. The measured
increase in plan time is smaller than the change in solid draw time.
Entities rose 9.330 → 9.558 and GUI draw 4.752 → 4.870 ms/frame.
Tick and preparation also rose. Solid improved in some matched route
intervals and was slower in others. The slowest 21 frames in each
common interval spent on average 41.72 → 40.90 ms in solid and
13.82 → 17.02 ms in preparation. These captures do not attribute the
frame tail or FPS change to culling alone.

The steady standing counts show the mechanism works, but the mixed
route times and frame tail do not establish a useful overall gain.
The face-bound code was reverted. GitHub control A is the reference
for the next isolated trial. Solid took more wall time than entities in
all thirty full five-second walk blocks, keeping it the priority.

### Pack compatible solid ranges during existing arena compaction

Upstream was reviewed at `2e7d2c6bb6f533224df1c4dfaf67548b9bd2c7c9`,
288 commits past the integrated pin. `eee912b040` clusters terrain
by locality so the GPU can process smaller, tighter meshlets. It also
keeps the relative emission order of overlapping quads. DX9 applies
the same locality principle to the existing submission batches.
`1fd5f925a8` reduces shared mesher and ambient occlusion preparation.
`d8f558197d` requires the modern compute and depth pyramid path.
The dev trial uses the current shared client revision.

Before compaction, vertex data is laid out section by section.
Different atlas pages, cutout states and translucent tails can
separate opaque draw ranges that share one DX9 state key. A resident
compaction job on dev SWVP now tries to put compatible ranges side
by side in its existing replacement arena. The layout is stable
within each page and cutout state. Per-section source indices, facing,
fog selection and translucent emission order remain valid. The
existing batch merger can make one tight draw out of adjacent visible
ranges. Any skipped geometry still leaves a gap between draws.

`mesh/compact/materials.rs` validates and packs up to 512 ranges.
The extra worker payload is one encoded arena of at most 2 MiB.
It uses the existing single compaction job and page-size bound.
Jobs with invalid, excessive or already contiguous ranges use the
original layout. `mesh/compact.rs` keeps the same revision checks and
allocates the replacement VB before releasing the old one. The range
mapping lives with the resident arena, with the original compressed
shadows available for eviction, reload and Reset. `mesh.rs` and
`frame.rs` look up the section's sorted source slices. Arrivals and
demand uploads keep the original layout. Hardware VP uses the existing
compact vertex and upload path.

The log reports `solid_material_packed_arenas`. A useful result should
show fewer solid indexed draws at comparable submitted vertex counts
and a lower solid wall time on the same route. Compare the sum of
terrain cache, indices/cold draws and solid submission as well as the
whole frame and its tail. Check cutouts, terrain edits and resize on
the native hardware. The transparency issue remains a separate test.

### Windows 7 packages for resident material packing

[Run 45160459036](https://github.com/Mamsikas/horizon-legacy/actions/runs/45160459036)
built candidate C at `ef6b3bf914bce657e797b87e6fd053ce98c419c0`.
Both jobs passed the executable Win7 import audit, the 15 import-policy
tests and the CPU resource and embedded SM2 checks.
Local Win7 dev client checks passed for both architectures. The ordinary
x64 client and Win7 renderer test targets compiled. The host D3D9 dev
suite passed 32 tests. The host harness ran the two packing tests with
the real encoded vertex format and checked 32,768 combinations of
visible packets and fog states. It recovered the same bytes and
primitive order per draw group with no increase in draw count.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| C x64 | [14813745736](https://github.com/Mamsikas/horizon-legacy/actions/runs/45160459036/artifacts/14813745736) | `59fb023de2764d367d5bed5a6190299d57df92fec034816a159bfd48e4153f06` |
| C x86 | [14813847027](https://github.com/Mamsikas/horizon-legacy/actions/runs/45160459036/artifacts/14813847027) | `75b1ce82f2a5bfbc9f2d1a7682b361c8817c4414cf6ff3b2e6656242fa33444c` |

Compare C with the existing GitHub control A `9b88f7f952`. The captures
in this iteration provide the reference for the first hardware run.
Win7 static imports and CPU tests do not establish GMA FPS, visual
parity or Reset and HD4570 behaviour.

### GMA resident material result, 2026-11-24

The standing capture `profile-20261124-142211Z.hzperf`, walk capture
`profile-20261124-143159Z.hzperf` and `latest (5).log` identify clean C
`ef6b3bf914bce657e797b87e6fd053ce98c419c0`. Control A is clean
`9b88f7f95204e777498c747ace0a2836f30bb2ff`. Both runs used GMA3150 with
Chell 1.8b, HAL SWVP, FFP32, PS2, 1024×600 RGB565 and matching recorded
options and toolchains. Native call and vertex counts use complete
five-second log windows. Frame and pass times use the full captures.

| Metric | A | C |
| --- | ---: | ---: |
| Walk seconds / frames | 153.358 / 2147 | 152.893 / 2171 |
| Walk FPS | 14.000 | 14.199 |
| Walk DX9 wall, ms/frame | 53.369 | 51.995 |
| Walk solid wall, ms/frame | 31.754 | 29.988 |
| Walk solid indexed draws/frame | 283.50 | 160.88 |
| Walk solid indexed NumVertices/frame | 85,881 | 85,698 |
| Walk frame p50 / p95 / p99, ms | 69.10 / 107.13 / 125.08 | 67.13 / 108.21 / 153.02 |
| Walk slowest 1% mean, ms | 179.36 | 196.04 |
| Standing seconds / frames | 120.712 / 4508 | 142.609 / 5601 |
| Standing FPS | 37.345 | 39.275 |
| Standing solid indexed draws/frame | 43 | 30 |
| Standing solid indexed NumVertices/frame | 24,624 | 24,624 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [40,50) | [20,25) / [30,40) / [30,40) |
| Standing slowest 1% mean, ms | 57.69 | 60.97 |

On the common first 150 seconds of walk, FPS was 13.993 → 14.180,
DX9 wall was 53.330 → 52.018 ms/frame and solid fell from 31.569 to
29.872 ms/frame. Solid improved in 26 of 30 five-second blocks.
Terrain cache rose 0.344 → 0.360 ms/frame and indices/cold draws rose
0.134 → 0.147. Entities were 9.330 → 9.558 ms/frame. The common first
120 seconds of standing reached 37.342 → 38.267 FPS, with solid at
10.088 → 9.812 ms/frame.

Twenty-nine full walk log windows per build covered 2,049 and 2,074
frames, with no aborted frames or recorded COM failures. C had
7–15 packed arenas in every window and four in each standing window.
Solid submitted 0.2% fewer advertised vertices with 43% fewer draws on
walk. There were no per-frame solid VB or IB uploads.
Measured main-thread execution across the walk windows was 66.57 →
65.05 ms/frame. GPU timestamps were absent.

On walk, C had 23 frames over 125 ms during seconds 15–30. A had none
in that interval. The p99 for the rest of the common 150 seconds was
127.72 → 125.72 ms. This split locates the main regression in the tail.
The 15–30 second interval shows higher solid, tick and prepare wall
times. Compactions continued in later windows with lower solid time.
The log aggregates five seconds of work, so it cannot assign the spikes
to individual jobs. Comparisons align by time from record start and
cannot guarantee identical camera positions. Keep C in dev for its
observed solid improvement and retest the walk tail before promotion.

### Reduce FFP shadow decode cost in resident material compaction

`geometry.rs` restores each 16-vertex byte plane and its XOR prefix in
one pass for compressed full FFP shadows in the existing dev SWVP
material-compaction job. Each byte keeps its prefix across blocks.
The worker uses 512 bytes of temporary plane storage and 32 bytes of
prefix storage. It retains the original encoded layout and leaves
the raw shadow copy and compact hardware formats on the existing path.
`terrain.rs` exposes the scoped append operation with the same checked
size, encoding and rollback checks.

`mesh/compact.rs` selects this operation for the existing material
plan, before packing, within the same single job and 2 MiB arena limit.
It measures wall time for appending and decoding the planned sections
when diagnostics are enabled. `frame.rs` reports the resulting
`material_compaction_decode` totals for collected jobs in the existing
five-second log. Fields record job count, restored bytes, sum and max
elapsed milliseconds. The interval excludes the material packing and
the owner thread's VB creation, and includes jobs later discarded on
revision mismatch. Draws, arena mapping, revision checks and lifecycle
use the same C code.

The 33 host D3D9 dev tests include exact float bit patterns, partial
blocks and compressed and pending raw shadows. The host packing
harness passed 32,768 combinations of visible packets and fog states.
A local Xeon Platinum 8573C benchmark ran the real append operations
on synthetic section shadows with pinned Rust, ThinLTO and SSE3/SSSE3.
The times include allocation, LZ4 decode and restoration into a
combined buffer. Each entry is the median of nine alternating rounds.

| Restored vertices | C, µs/job | D, µs/job |
| ---: | ---: | ---: |
| 2,048 | 90.66 | 46.41 |
| 8,192 | 352.54 | 169.05 |
| 65,536 | 2675.18 | 1155.98 |

Compare D to C on the fixed walk using the full frame distribution,
the 15–30 second interval, renderer and solid wall, and the new log
line. The host measurement covers only CPU shadow append. GMA frame
times and native visuals, resize, Reset and HD4570 await hardware.

Upstream review at `1a8910c3e9267a2f339f0d1db295ccdfa022f376` included
shared upload queue work in `cbac118119` and cave graph work in
`cb2132352e`. The modern shader changes in `d41da14ca2` target wgpu.
The integrated upstream pin for this experiment remains `10b9f34727`.

### Windows 7 packages for FFP shadow decode

[Run 45425376467](https://github.com/Mamsikas/horizon-legacy/actions/runs/45425376467) built candidate D
at `3f6bb578c2ea8e3b08491277c7010733a4ebe0d8` on `dx9-dev`. Both
architectures passed the Win7 executable import audit, 15 import-policy
tests and the CPU resource and embedded SM2 tests. Local Win7 client
checks also passed for dev x64 and x86 and ordinary x64.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| D x64 | [14938616921](https://github.com/Mamsikas/horizon-legacy/actions/runs/45425376467/artifacts/14938616921) | `47fec4f56d3559ab3bca09c7849a46aca67566c674f57ab8d37f97cbef7564d2` |
| D x86 | [14937711614](https://github.com/Mamsikas/horizon-legacy/actions/runs/45425376467/artifacts/14937711614) | `2a05a298888b63d7ee5ff74b0385c0809c7bf9e898476678d00e729caa64c1f1` |

Use the existing C x64 walk as the control and record the same route
with D x64. Keep the dev diagnostics and attach the client profile and
latest log. The C x64 package remains available from [run 45160459036](https://github.com/Mamsikas/horizon-legacy/actions/runs/45160459036/artifacts/14813745736).

### GMA FFP shadow decode result, 2026-11-25

`profile-20261125-085014Z.hzperf` is the walk and
`profile-20261125-084745Z.hzperf` is standing. `latest (6).log`
identifies clean D `3f6bb578c2ea8e3b08491277c7010733a4ebe0d8`, with
the same x64 toolchain, GMA3150 Chell 1.8b HAL SWVP, 1024×600 RGB565,
FFP32 and PS2 as C. The recorded options match for each scene.

| Metric | C | D |
| --- | ---: | ---: |
| Walk seconds / frames | 152.893 / 2171 | 152.692 / 2208 |
| Walk FPS | 14.199 | 14.461 |
| Walk DX9 wall, ms/frame | 51.995 | 51.432 |
| Walk solid wall, ms/frame | 29.988 | 29.637 |
| Walk frame p50 / p95 / p99, ms | 67.13 / 108.21 / 153.02 | 66.37 / 106.38 / 150.04 |
| Walk slowest 1% mean, ms | 196.04 | 201.67 |
| Walk solid indexed draws/frame | 160.88 | 159.10 |
| Walk solid indexed NumVertices/frame | 85,698 | 85,239 |
| Walk entities wall, ms/frame | 9.426 | 9.257 |
| Walk dynamic entity indexed NumVertices/frame | 8,715 | 8,555 |
| Standing FPS, common first 115 s | 37.974 | 35.870 |
| Standing solid indexed draws/frame | 30 | 32 |
| Standing slowest 1% mean, whole capture, ms | 60.97 | 76.90 |

Timing rows use whole captures unless stated. Draw and vertex rows use
whole native log windows. On the common first 150 seconds of walk, FPS
was 14.180 → 14.460 and solid draw wall was 29.872 → 29.521 ms/frame.
Control A was 13.993 FPS and 31.569 ms/frame for solid on that interval.
C and D had 23 of 185 and 25 of 200 frames over 125 ms during seconds
15–30. Both captures have their longest isolated frame near 39.3 s.

The entity stage accounted for 13.39% of walk frame time in both C and
D. The once-per-second entity counter had a median of 86 in both runs.
Dynamic submit nevertheless used 8,715 → 8,555 indexed vertices and
6.19 → 5.95 draws/frame. In the earlier A/B walk over 150 seconds,
entities rose from 9.330 to 9.558 ms/frame. A symmetric weighting of
the five-second blocks assigns 0.10 ms of that delta to the differing
frame counts across blocks and 0.13 ms to the times within blocks.
Blocks align by elapsed time. Visibility, geometry, draw state and
driver waits can vary within them.

D logged 135 planned material-compaction jobs in 29 full walk
windows. Decode appended 177.84 MiB of encoded vertices in 2.94 s of
elapsed worker time, averaging 21.78 ms/job with a 41.59 ms maximum.
This runs alongside the frame thread. C has no matching worker timer.
Standing had no collected material-decode jobs in its full windows,
with 24,624 advertised solid vertices/frame in both builds and four
versus five packed arenas. Two D standing frames took 614 and 430 ms
with renderer spans of 28 and 32 ms. The standing result records
both the lower mean FPS and the larger isolated spikes.

There were zero aborted frames or recorded COM failures in the
selected windows. GPU timestamps were absent. Retain the byte-exact
decode change in dev. The walk mean improved in this pair and the
slowest frames still need attention. The captures cannot isolate an
FPS gain from D's decode change. Native visual, resize, Reset and
HD4570 coverage is still open.

#### Sensitivity to route segments

Use the first 150 seconds and sum the three sibling terrain spans
`solid`, `cache` and `indices/cold draws`. The overall result divides
total stage wall time by total frames. Recalculate it ten times,
omitting the same 15-second segment from both captures each time.

| Pair | Delta, ms/frame | Improved segments | Delta range with one segment omitted, ms/frame |
| --- | ---: | ---: | ---: |
| A → B, face bounds | −0.143 | 7/10 | −0.505 to +0.083 |
| A → C, material packing | −1.669 | 9/10 | −2.377 to −1.444 |
| C → D, shadow decode | −0.348 | 8/10 | −0.400 to −0.291 |

The interval check tests dependence on a single segment within these
runs. Independent repeats measure run-to-run variation. Preserve both
candidate and control SHAs for close results. Judge those changes
using another paired run when the choice matters. Use per-pass draw
and vertex counts to verify the mechanism, and the full distributions
from both scenes to judge FPS and frame pacing. B's average terrain
effect is inconclusive. C's reduction in submitted draw calls also
appears at constant submitted vertices in standing. D changes worker
decode and reporting. Its entity-stage timings describe scene and
timing variation observed across C and D.

## November 25 long GMA repeats and RTX reload captures

Both GMA files named `D_gma_*.hzperf` belong to C
`ef6b3bf914bce657e797b87e6fd053ce98c419c0`. The client profile-start
times match the standing and walk in `D.log` at 16:13:40 and 16:17:20
local time. The log has one clean build identity. `С.log` identifies
the same C revision for the other pair. `B (2).log` identifies clean
B `2203e06b145335af37ef6c4993bc14ed2b1dcad3`. The subsequent
`realgmaD_stand.hzperf` and `realgmaD_walk.hzperf` match the profile
starts at 17:18:11 and 17:22:03 in `D_gma_real.log`. That log identifies
clean D `3f6bb578c2ea8e3b08491277c7010733a4ebe0d8`. All pairs are N455,
Chell 1.8b GMA3150 HAL SWVP, x64, 1024×600, RGB565 and the same
compiler/toolkit. The earlier short D pair remains valid.

| Metric | B | C | C repeat (files labelled D) | D |
| --- | ---: | ---: | ---: | ---: |
| Walk seconds / frames | 298.417 / 4253 | 299.523 / 4342 | 300.357 / 4351 | 299.301 / 4399 |
| Walk FPS | 14.252 | 14.496 | 14.486 | 14.698 |
| Walk DX9 wall, ms/frame | 52.224 | 51.234 | 51.056 | 50.439 |
| Walk solid wall, ms/frame | 30.510 | 29.623 | 29.631 | 29.268 |
| Walk solid indexed draws/frame | 266.31 | 161.89 | 159.63 | 159.68 |
| Walk solid indexed NumVertices/frame | 82,412 | 85,942 | 86,004 | 86,179 |
| Walk frame p50 / p95 / p99, ms | 68.09 / 102.69 / 117.45 | 66.42 / 104.00 / 128.51 | 66.58 / 103.69 / 135.91 | 65.43 / 103.88 / 121.70 |
| Walk slowest 1% mean, ms | 157.96 | 174.16 | 182.82 | 170.39 |
| Walk closing process RSS, MiB | 722.2 | 815.0 | 819.1 | 705.2 |
| Standing FPS | 39.958 | 40.009 | 41.521 | 38.672 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [40,50) | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [40,50) |
| Standing slowest 1% mean, ms | 49.03 | 52.17 | 48.28 | 49.91 |
| Standing closing process RSS, MiB | 660.2 | 571.0 | 566.1 | 734.1 |

On the common 295 seconds, solid was 30.423, 29.520, 29.511 and 29.179
ms/frame. The combined solid, indices/cold draws and terrain cache time
improved against B even when each 15-second segment is omitted in
turn. The two C runs have a 7.40 ms walk p99 difference on the same
binary. Standing differs by 1.51 FPS across those runs. B has a better
walk p99 and lower ending RSS in this set. Both C runs retain about
4 MiB of shadows and 27–28 MiB of buffers versus B's 4 and 27 MiB
at capture end. The recorded renderer allocations explain little
of the 93–97 MiB RSS difference.

The native counters cover 58 complete walk windows per build. They
record no aborted frames or COM failures. The two C runs took about
11.02 and 11.03 s of worker wall time across 3,823 and 3,858 staged
sections. Worker execution overlaps the game thread, which accounted
for 92.73% and 92.50% of elapsed time. That makes terrain preparation
worth reducing for N455 alongside the 29.6 ms solid submit stage.

D improves walk on both whole-capture mean and p99 against the two C
runs. Within the first 30 seconds B, C, C repeat and D have 11, 33, 35
and 20 frames over 125 ms. D's native walk windows contain 3,856
staged sections, 11.20 s of conversion wall and 271 collected
material-decode jobs. The latter total 6.03 s of parallel worker wall
for 357.84 MiB of restored bytes. The game's render thread was active
92.90% of elapsed walk time. The 68 solid samples total 1.76 s of
thread execution in 1.93 s of wall time, with coarse Windows CPU
accounting. D's standing has no staged sections
or material-decode jobs in its full log windows. Its lower mean FPS
and higher RSS in standing belong in the comparison and have no
direct worker-duration attribution. D remains the dev baseline.

### RTX 3050 and F3+A

The RTX DX9 capture is clean D `3f6bb578c2ea8e3b08491277c7010733a4ebe0d8`,
HAL hardware VP with compact vertex support, 1920×1080 RGB565. The
three wgpu captures are Horizon Nightly `f1bb66f353cf67f2aa4665293fc75c8d91186fc7`,
25 commits after the fork's shared pin. The logs place F3+A at about
three seconds. The capture metadata records profiler options. Full
graphics settings and identical game binaries are unverified.

| Metric | DX9 D | OpenGL | DX12 | Vulkan |
| --- | ---: | ---: | ---: | ---: |
| Full capture FPS | 173.09 | 256.32 | 364.07 | 372.79 |
| FPS over seconds 20–60 | 160.50 | 259.70 | 371.30 | 379.07 |
| Renderer wall over seconds 20–60, ms/frame | 4.762 | 3.400 | 2.315 | 2.225 |
| Slowest 1% mean, whole capture, ms | 16.42 | 10.08 | 9.12 | 7.54 |
| End process RSS, MiB | 2657.4 | 1139.4 | 1396.6 | 1154.8 |
| End section arenas, MiB | 1019.0 | 792.0 | 787.3 | 787.3 |
| End live section vertices, MiB | 932.6 | 750.0 | 749.8 | 749.7 |

The DX9 scene had 3,272 visible sections before F3+A. The first post-
reload snapshots at 8.2, 13.2, 18.2 and 23.2 s have 1,554, 2,293,
2,906 and 3,272 visible sections. The rise from 479 to 982 MiB of
buffer bytes tracks that refill. Displayed geometry initially drops
and the frame rate temporarily rises. At 15–20 s, DX9 runs at 117.4
FPS with 1.722 ms of index planning/cold draws, 2.624 ms of solid
and 0.452 ms of arrival uploads per frame. The staged arrival
completion and arena logs show both page fragmentation and subsequent
compactions. The wgpu arena size and used geometry are already close
to the starting values at the 10 s snapshot. The samples bound the
reload progression without timing a complete-image threshold.

Both versions call `all_sections_changed` and rebuild loaded sections.
DX9 converts each CPU section to atlas geometry and retained shadows
on a single staging worker, then allocates immutable native VBs.
The tested wgpu revision uploads packed input to ranges of shared arena
buffers using staged copies, as in `gfx.rs::upload_mesh`. Its
`SectionLists::draw` reuses bindings for adjacent page runs and uses
multi-draw where supported. DX9 still makes about 1,800 solid draws
per frame late in this RTX run. Over seconds 20–60, DX9 spends
2.165 ms on solid, 0.768 ms on translucent and 0.758 ms on solid
plans/cold draws. Its shared `prepare` also takes 1.116 ms/frame
versus 0.230–0.274 ms/frame on wgpu, with most of the difference in
block-entity geometry. These are separate limits on the comparison.
DX9 has no GPU timestamps. Wgpu's health GPU medians in this interval
are about 2.88 ms on GL, 2.26 ms on DX12 and 2.40 ms on Vulkan.

At the last full DX9 log window, about 98.5% of terrain buffer bytes
use the wide 28-byte layout. The 20-byte layout requires exact position,
UV and light coordinates throughout a section, so an unrepresentable
position can put the section in the wide format. DX9 also retains
281.7 MiB of encoded CPU shadows for re-upload,
eviction and Reset. Arena bytes are allocation counts. RSS includes
the whole process and driver mappings and gives no exact VRAM
measurement. Together, the live payload, unused arena space and
CPU shadows establish specific differences. They leave some of the
process RSS gap unattributed. Future GMA decisions use its two scenes
and their geometry and frame costs. The RTX paths are a separate
architecture comparison.

### Write FFP shadow deltas directly during terrain preparation

The next dev candidate E changes one step of CPU mesh preparation in
`crates/horizon-client-d3d9/src/geometry.rs`. D copies interleaved
vertex bytes, computes the bytewise XOR against the previous vertex
and transposes the deltas into planes before LZ4. E writes each delta
directly into the plane using the previous source byte. It reuses the
encoder's existing scratch buffer and carries 32 previous bytes
across each 16-vertex block, including partial blocks. The bytes
passed to LZ4 and the compressed and raw shadow layouts are identical.
The change is active for full FFP encoding in dev builds. The 20/28-byte
hardware formats use the existing encoder.

This removes CPU work from the bounded worker that prepared about
3,800 sections in each long C walk. It also applies when that worker
compresses an edit's previously published raw shadow. The packing
and draw algorithms from D consume the same vertex bytes and material
ranges. The codec change adds no budget, resource ownership or
invalidation dependency.

The host check compares the exact pre-LZ4 bytes to the old algorithm
across block edges and scratch reuse. The 34 host DX9 dev tests and
32 ordinary tests passed. A Xeon Platinum 8573C run timed the real
`MeshData::from_encoded` operation including LZ4 on synthetic section
data. These are medians of nine alternating runs with the pinned
compiler, ThinLTO and SSE3/SSSE3. Each pair produced the same output size.

| Vertices per section | D, µs/section | E, µs/section |
| ---: | ---: | ---: |
| 512 | 28.506 | 17.192 |
| 2,048 | 112.889 | 60.398 |
| 8,192 | 456.366 | 250.632 |
| 32,768 | 1800.695 | 978.223 |

The host result describes encoding cost. Use the existing
`realgmaD_walk.hzperf` and `realgmaD_stand.hzperf` as controls for
300 seconds of walk and 180 seconds of standing on E. Compare
staging completed counts, conversion wall time, frame distributions
and solid work. Confirm the build SHA in the startup log before
recording. The long C duplicates establish a reference for this
route's timing variation.

### Windows 7 packages for direct FFP shadow encoding

[Run 45594475289](https://github.com/Mamsikas/horizon-legacy/actions/runs/45594475289) built E
`f9b94f9f45ce480b258d40f4ed728a1ef423ab35` from `dx9-dev`.
Both packages passed the native import audit, 15 Win7 import-policy
tests and the CPU resource and embedded SM2 tests. Local client
checks passed for dev x64 and x86 and ordinary x64.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| E x64 | [15014131349](https://github.com/Mamsikas/horizon-legacy/actions/runs/45594475289/artifacts/15014131349) | `514e7cbca647295ed8b1f4eb6853772eb4115e55e218ff008c051ef74a29abde` |
| E x86 | [15013409265](https://github.com/Mamsikas/horizon-legacy/actions/runs/45594475289/artifacts/15013409265) | `073fb2c717db45a0242bde93f7846816e6b97f6fa12fc25924b6e74627653775` |

The x64 package matches the GMA control architecture. GMA and HD4570
graphics, resize and Reset checks await native testing of E.

### GMA direct FFP encoding result, 2026-11-25

`E.log` identifies clean E `f9b94f9f45ce480b258d40f4ed728a1ef423ab35`
and matches all three capture starts. The Chell 1.8b GMA3150 HAL, SWVP,
FFP32, RGB565, 1024×600, toolchain and architecture match the verified
long D control. Use `E_walk2.hzperf` for the full route comparison.
Only the first 145 seconds of the other walk are used to compare the
route before the reported zombie interruption.

| Metric | D | E walk2 |
| --- | ---: | ---: |
| Walk seconds / frames | 299.301 / 4399 | 299.129 / 4487 |
| Walk FPS | 14.698 | 15.000 |
| Walk DX9 wall, ms/frame | 50.439 | 49.507 |
| Walk solid wall, ms/frame | 29.268 | 28.641 |
| Walk frame p50 / p95 / p99, ms | 65.43 / 103.88 / 121.70 | 64.99 / 99.77 / 119.52 |
| Walk slowest 1% mean, ms | 170.39 | 146.46 |
| Walk solid indexed draws/frame | 159.68 | 161.81 |
| Walk solid indexed NumVertices/frame | 86,179 | 85,971 |
| Standing FPS | 38.672 | 41.176 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [40,50) | [20,25) / [30,40) / [30,40) |
| Standing slowest 1% mean, ms | 49.91 | 42.15 |

The 58 whole log windows in each walk contain 3,856 staged section
results on D and 3,859 and 3,846 on E. Total conversion wall is 11.20 s
on D and 8.61 and 8.56 s on E. This corresponds to 2.904 ms/section
versus 2.230 and 2.225. Even over just the common first 145 seconds,
the means are 2.872 ms on D and 2.244 and 2.254 on E. This measures
the whole parallel conversion stage on GMA, including scene-dependent
work. The exact byte checks and the host codec experiment isolate
the reduced encoding work. Keep E in dev.

The same first 145 seconds reach 14.490 FPS on D and 14.476 and
15.028 on E. On the common first 295 seconds, clean E gains 0.308 FPS
and 0.660 ms/frame in the sum of solid, cache and indices/cold draws.
The terrain gain persists when any one 15-second segment is omitted.
Clean E has 38 frames over 125 ms versus 34 on D, with smaller worst
spikes overall. Its most expensive staged section took 110.73 ms
versus 24.03 on D. Neither standing run performed bulk staging or
resident shadow decode during the recorded windows. The standing
FPS difference therefore cannot measure encoding cost directly.
Native windows have zero COM failures or aborted frames. DX9 GPU
timestamps remain unavailable.

### Reuse texture-stage and sampler values after a successful Present

The E log has an average of 39.6 actual sampler setters and 77.0
texture-stage setters per walk frame. Standing has 13 and 19. The
solid pass accounts for 12 and 16 per frame in either scene. E
forgets these values at each frame start, even when the last requests
from the preceding scene agree with the first requested values.
Reuse the native device's tracked numeric values through a clean
Present on the dev SWVP path.

`device.rs` moves the existing sampler and stage slots onto the
native device owner so a renderer reuse shares the same record of
actual COM values. The setter wrappers keep the existing requests
and actual-call counters. `texture_state_cache.rs` remembers only
successful setters. A failed setter forgets its slot and an incomplete
frame resets the table on the next begin. Lost device, Reset,
presentation rebuild and resource-pack renderer replacement invalidate
the table. D3D9
render state, resource bindings, shader state and transforms still
follow their frame-start setup. Hardware VP and ordinary builds
use a fresh table at frame start.

The table has 141 numeric entries and one frame flag per device. It
holds no COM resources. The CPU test checks repeat elision, a failed
setter, a frame without Present, explicit invalidation and the
per-frame fallback. All 35 dev tests and 33 ordinary tests passed
on the host. The hardware comparison uses the existing clean
E walk and standing as the control. Compare actual sampler and TSS
sets per frame alongside draw and vertex counts, pass wall time and
frame distribution. Also exercise fog, texture filtering, HUD clips,
glint, resize and resource-pack reload on the native device.

### Windows 7 packages for texture-state reuse

[Run 45603122656](https://github.com/Mamsikas/horizon-legacy/actions/runs/45603122656) built F
at `4e9eddda3b61b92f6f886c4990227a3184d24f0f` on `dx9-dev`.
Both architectures passed the Win7 executable import audit, 15 import-policy
tests, and the CPU resource and embedded SM2 tests. Local client checks
passed for dev x64 and x86 and ordinary x64. A host replay of the actual
cache logic matched the baseline numeric state after 983,040 synthetic
requests across 4,096 frames, including simulated setter failures and
invalidations. Real driver rendering and time remain hardware checks.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| F x64 | [15017957505](https://github.com/Mamsikas/horizon-legacy/actions/runs/45603122656/artifacts/15017957505) | `808b54a520d0443987fda8c238bbabbb0a43d1ec3eca81aef35174bc6b20d1d2` |
| F x86 | [15017762116](https://github.com/Mamsikas/horizon-legacy/actions/runs/45603122656/artifacts/15017762116) | `d74865c14d48b39c6bbb78b71e26867c3ba7c7df766c2c922b4203c56debbe26` |

Use `E_walk2.hzperf` and `E_stand.hzperf` as the controls for
F x64. Capture 300 seconds of the same walk, 180 seconds standing,
and the log. The F startup line reads
`D3D9 texture_state_cache retain_after_present=true` on dev SWVP.

### GMA texture-state reuse result and rollback, 2026-11-25

The F log identifies the clean F SHA above and matches both capture
starts. E and F use GMA3150 Chell 1.8b, HAL SWVP, FFP32, Win7 x64,
RGB565 and 1024×600. The captures expose the same recorded settings.
E walk2 is the full route control.

| GMA metric | E | F |
| --- | ---: | ---: |
| Walk seconds / frames | 299.129 / 4487 | 298.944 / 4347 |
| Walk FPS | 15.000 | 14.541 |
| Walk DX9 wall, ms/frame | 49.507 | 50.953 |
| Walk solid wall, ms/frame | 28.641 | 29.327 |
| Walk entities / translucent / GUI wall, ms/frame | 8.907 / 3.235 / 4.684 | 9.265 / 3.358 / 4.813 |
| Walk frame p50 / p95 / p99, ms | 64.99 / 99.77 / 119.52 | 66.31 / 104.09 / 126.51 |
| Walk slowest 1% mean, ms | 146.46 | 170.05 |
| Walk sampler / TSS calls per frame | 39.60 / 76.96 | 28.68 / 58.20 |
| Walk solid sampler / TSS calls per frame | 12 / 16 | 1 / 1 |
| Walk solid indexed draws / NumVertices per frame | 161.81 / 85,971 | 163.41 / 86,254 |
| Standing seconds / frames | 180.641 / 7438 | 179.864 / 7076 |
| Standing FPS | 41.176 | 39.341 |
| Standing DX9 / solid / translucent wall, ms/frame | 20.001 / 8.977 / 7.324 | 20.963 / 9.382 / 7.694 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [40,50) |
| Standing slowest 1% mean, ms | 42.15 | 51.35 |
| Standing sampler / TSS calls per frame | 13 / 19 | 2 / 4 |

There were 58 full log windows per walk (4,387 E and 4,255 F frames)
and 35 E and 34 F standing windows. No COM failures or aborted
frames were recorded. The setter reduction is reproducible in the
log. The observed frame and DX9 wall times worsened in both scenes.
Standing advertised 24,624 solid and 20,084 translucent vertices in
both tests, with 29 versus 31 solid draws and 1.00 versus 3.13 GUI
DrawPrimitive calls. Its median complete-window FPS was 44.90 versus
44.06. The larger mean difference includes several slower windows.

The first 30 seconds of walk show 13.53 versus 12.27 FPS and 52.25
versus 57.89 ms DX9 wall. The 145–295 second segment shows 14.99
versus 14.85 FPS and 49.57 versus 49.88 ms, with p99 improving from
114.65 to 112.18 ms over that segment. On the common first 295 seconds,
omitting any one 15-second segment still leaves F down by 0.31–0.50 FPS.
The earlier two E walks differ by 0.55 FPS over their common first
145 seconds before the reported interruption. Time-aligned five-second
windows rarely matched both solid ranges and entity geometry closely.
Renderer wall includes driver work and possible waits. The aggregate
counters and sampled thread time cannot price the skipped setters or
assign the slowdown to the cache itself. F has no measured benefit
that offsets its slower recordings, so restore E's per-frame sampler
and texture-stage setup for the next trial.

### Pack compatible solid ranges on first upload

The GMA F walk moves through 1,379 new arrival pages covering 2,336
section arrivals between the first and last complete log windows.
The median snapshot has 10 material-packed arenas out of 24 resident
arenas. Packing currently occurs during resident compaction. On the
newly loaded pages, solid still submits separate ranges around other
materials and translucent spans until a replacement arena is built.
The captured walk spends 29.33 ms/frame on solid with 163.41 indexed
draws and 86,254 vertices in the submitted ranges. The sky span is only
0.04 ms/frame with the tested options, so upstream's reverse-Z sky
reordering in `e549bffef3` is outside this experiment.

Horizon wgpu's `gfx.rs::upload_mesh` places new sections in shared
pages, and `SectionLists::draw` reuses vertex and index bindings across
adjacent page runs. The DX9 arrival path already batches compatible
sections into one native VB. G applies the existing resident material
packer at this first upload in a dev SWVP build. Moving the same
material ranges together allows the existing solid draw plan to
merge adjacent visible ranges. Each draw retains its exact 16-bit
indexed bounds. The driver still processes the same submitted
vertices for identical visibility. There is no new native buffer
allocation beyond the arrival VB.

`legacy/mesh/materials.rs` is shared by resident compaction and
`legacy/mesh/arrival.rs`. An arrival page must contain at least two
whole current sections with contiguous source coverage. The packer
retains original primitive order within each material and retains
source order within each section's translucent ranges. Existing fog,
cutout, facing and visibility rules still decide which ranges can
merge. The former layout serves single or split sections, holes from
stale revisions, or pages outside the 512-range budget or without more
material adjacency. Synchronous edits, demand loading, ordinary
builds and HW VS2 use their previous arrival path. The original
CPU shadow and existing Reset/eviction lifecycle are retained.
Packing adds at most one temporary encoded page below 2 MiB plus
bounded metadata. It adds a render-thread copy only when packing
succeeds. A failed native upload still falls back to demand loading.

`mesh.rs` selects the bulk arrival path. `legacy.rs` and
`legacy/frame.rs` expose `material_packed_pages_total` on the
existing diagnostic line. `d3d9_arrival_material_pack` measures
planning and copying within the enclosing arrival span. For the
same GMA route, compare that arrival cost, solid counts, ranges'
NumVertices, solid wall time and frame tails to E walk2. Standing
is a regression check. The CPU cases check byte-identical source
slices, stable material order, and original-layout fallbacks.

### Windows 7 packages for first-upload material packing

[Run 45619586052](https://github.com/Mamsikas/horizon-legacy/actions/runs/45619586052) built G
at `9d042bbfa4efd8c26c136bc36797cb7712319c27` on `dx9-dev`.
Both packages passed the executable import audit, 15 import-policy
tests per architecture, and the CPU resource and embedded SM2 checks.
Local checks covered dev x64 and x86 and ordinary x64. The host passed
34 dev and 32 ordinary DX9 tests. Four targeted material tests covered
exact byte mapping, fallback for incomplete or noncontiguous arrivals
and draw order under different visibility and fog masks.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| G x64 | [15026686277](https://github.com/Mamsikas/horizon-legacy/actions/runs/45619586052/artifacts/15026686277) | `67e09be5ac25f12488b08995b624e59d07ea49b7d70fe9174fadb9023712d807` |
| G x86 | [15027301332](https://github.com/Mamsikas/horizon-legacy/actions/runs/45619586052/artifacts/15027301332) | `5c0ebc9c6fbaef9467f1526a92a9c58fc30c57b5d2c47f6090f52d25b8e9ddc7` |

Use G x64 with the existing E x64 control recordings. Record the
same 300-second walk and 180-second standing, plus `latest.log`.
The log identifies G by `source_sha` and reports
`material_packed_pages_total`. Compare solid and arrival wall time
together with draw counts, range vertices and frame tails.
Native GMA3150 and HD4570 rendering, resize and Reset remain to be
checked. The package checks establish Win7 imports and build coverage.

### GMA first-upload material packing result and rollback, 2026-11-25

`G.log` identifies the clean G x64 SHA above, GMA3150 Chell 1.8b,
HAL SWVP FFP32, 1024×600 and RGB565. Its profiler starts match
`G_stand.hzperf` and `G_walk.hzperf`. Measurements use the recorded
intervals, after the owner waited for the server ping to settle.
The recorded settings match E.

| GMA metric | E | G |
| --- | ---: | ---: |
| Walk seconds / frames | 299.129 / 4487 | 300.017 / 4489 |
| Walk FPS | 15.000 | 14.962 |
| Walk DX9 wall, ms/frame | 49.507 | 49.580 |
| Walk solid wall, ms/frame | 28.641 | 28.437 |
| Walk arrival uploads, ms/frame | 0.287 | 0.351 |
| Walk first-upload material packing, ms/frame | — | 0.062 |
| Walk frame p50 / p95 / p99, ms | 64.99 / 99.77 / 119.52 | 64.46 / 100.89 / 122.32 |
| Walk slowest 1% mean, ms | 146.46 | 155.98 |
| Walk solid indexed draws/frame | 161.81 | 146.45 |
| Walk solid indexed NumVertices/frame | 85,971 | 86,722 |
| Standing seconds / frames | 180.641 / 7438 | 183.361 / 7302 |
| Standing FPS | 41.176 | 39.823 |
| Standing DX9 / solid / translucent wall, ms/frame | 20.001 / 8.977 / 7.324 | 20.674 / 9.314 / 7.578 |
| Standing solid indexed draws / NumVertices per frame | 29 / 24,624 | 30 / 24,624 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [30,40) |
| Standing slowest 1% mean, ms | 42.15 | 50.46 |

G's first and last complete walk windows track 1,360 new pages and
571 material-packed uploads. The median resident arena count is 22
in both walks, with 10 packed in E and 16 in G. Counts use 58 complete
E and 59 G windows. These show 9.5% fewer solid draw calls with 0.9%
more advertised vertices. Measured render-thread busy time is 93.7%
and 93.9% of the respective walk intervals. There were zero aborted
frames and no recorded COM failures. Hardware GPU timestamps are
unavailable on these recordings.

The first 30 seconds gain 0.67 FPS and 1.97 ms/frame of solid wall.
Over seconds 30–295 the solid saving is 0.062 ms/frame, alongside
0.061 ms/frame more arrival time. Over the common first 295 seconds,
omitting any one 15-second segment leaves an FPS change of
−0.16 to +0.05. G's standing has no arrivals or compaction during
the capture. It makes one more solid draw per frame, and there is
frame-to-frame timing variation in other passes. These results
cannot establish a packing-related standing slowdown.

Restore E's bulk upload layout. The draw count fell, while the
timings show no sustained renderer or frame-time benefit. Resident
material compaction remains the measured baseline.

### Reuse the DX9 atlas dimensions in UV conversion

On GMA G's walk spends 4.40 ms/frame in
`d3d9_dynamic_entity_convert` and 3.64 ms/frame in dynamic submit.
The native dynamic pass advertises 8,573 indexed vertices and
5.89 draws per frame. Recent terrain experiments reduced draw
counts while overall frame time stayed close to the control.
The next trial targets arithmetic in the existing DX9 atlas mapper.
Horizon wgpu's `entity.wgsl` can use base atlas UVs directly on its
ordinary entity path. DX9 must map from the shared virtual image to
resident physical pages. Its sprite path already stores a page
reciprocal in `AtlasUv`.

In `legacy/atlas.rs`, dev `PixelView::polygon` uses the existing
tile grid dimensions and shifts by the base-two exponent of its
tile size. Integer truncation and clamping remain exact. The
final normalization of physical coordinates multiplies by a
reciprocal computed once per `PixelPages` layout. Each physical
side is a power of two. Multiplying by this exact reciprocal
preserves the bits of the prior division for finite coordinates.
Virtual image dimensions can be arbitrary. The clipped polygon
bounds still use their original calculations.

The patch adds one f32 per physical layout, with the value rebuilt
when the layout is created. The main-atlas fallback uses the main
page scale. Test fixtures exercise fractional texels in a 17×13
virtual image, exclusive upper tile boundaries, clipping seams,
placement on both layouts, and fallback when compact slots are full.
The experiment is selected by the existing dev build. The code
uses the same atlas geometry on FFP and hardware VS2.
Compare the walk's dynamic convert span to E walk2 at comparable
submitted vertices and compare overall frame-time tails. Standing
also exercises the shared atlas path through the HUD.

### Windows 7 packages for atlas UV conversion

[Run 45645322017](https://github.com/Mamsikas/horizon-legacy/actions/runs/45645322017) built H
at `7d14444711e3625997c103c935cd4fbde9a15462` on `dx9-dev`. Both builds
passed the Win7 import audits, 15 import-policy tests per architecture,
and the DX9 CPU resource and embedded SM2 checks. Local Windows client
checks passed on dev x64 and x86 and ordinary x64. The host passed
34 dev and 32 ordinary backend tests. Three targeted atlas tests passed
against both conversion paths.

A host replay used the two live mapping routines on 294,912 quads
per timed sample, with ordinary and clipped UVs on each layout.
Each pair emitted matching page and UV hashes. The hot mapper's
x64 assembly uses two integer division sites and one packed float
division site, compared with eight and four on E. The host median
times are 22.03 to 21.80 ms on the shared pages and 22.32 to 22.76 ms
on the compact page. These changes are within the sample spread.
Native GMA CPU time, frame pacing and graphics remain hardware checks.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| H x64 | [15037214435](https://github.com/Mamsikas/horizon-legacy/actions/runs/45645322017/artifacts/15037214435) | `0286eb828fec3cdf5bf2ad971a18d47855e01a5382671b80e06ab12ed25b1792` |
| H x86 | [15040415355](https://github.com/Mamsikas/horizon-legacy/actions/runs/45645322017/artifacts/15040415355) | `1e2997faa714f1cda5ad2c1b5d74d5fce99600d07d45013f0cb9145f729f4765` |

Record the same 300-second walk and 180-second standing on H x64
with `latest.log`. Compare to the existing `E_walk2.hzperf` and
`E_stand.hzperf`. The main comparison is dynamic entity conversion
at comparable submitted geometry, with the GUI and whole-frame
times as regression checks. Native checks on GMA3150 and HD4570
are pending.

### GMA atlas UV result, captures of 2026-11-25

`H.log` identifies clean H x64 at the SHA above, on Chell 1.8b,
GMA3150 HAL SWVP with FFP32 and 1024×600 RGB565. Its profiler start
times match the two recordings. Their recorded settings match E.
The native counts use complete log windows and include no aborted
frames or logged COM failures. DX9 GPU timestamps are unavailable.

| GMA metric | E | H |
| --- | ---: | ---: |
| Walk seconds / frames | 299.129 / 4487 | 298.846 / 4510 |
| Walk FPS | 15.000 | 15.091 |
| Walk DX9 wall, ms/frame | 49.507 | 48.930 |
| Walk solid wall, ms/frame | 28.641 | 28.726 |
| Walk dynamic entity convert wall, ms/frame | 4.452 | 3.790 |
| Walk dynamic entity submit wall, ms/frame | 3.427 | 3.621 |
| Walk dynamic indexed vertices per frame | 8,678 | 8,630 |
| Walk dynamic indexed draws per frame | 6.05 | 5.98 |
| Walk GUI wall, ms/frame | 4.684 | 4.482 |
| Walk frame p50 / p95 / p99, ms | 64.99 / 99.77 / 119.52 | 64.56 / 98.69 / 111.36 |
| Walk slowest 1% mean, ms | 146.46 | 140.93 |
| Standing FPS | 41.176 | 39.979 |
| Standing DX9 wall, ms/frame | 20.001 | 20.592 |
| Standing GUI wall, ms/frame | 2.119 | 2.114 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [30,40) |
| Standing slowest 1% mean, ms | 42.15 | 47.34 |

Dynamic conversion falls by 0.66 ms/frame at 0.55% fewer submitted
indexed vertices. It falls in all 19 compared 15-second walk
segments. In seconds 30–295 it falls from 4.57 to 3.88 ms/frame.
Dynamic submission takes 0.19 ms/frame more over the whole walk.
On the common first 295 seconds, deleting any one 15-second segment
leaves a DX9 wall delta of −0.80 to −0.32 ms/frame and a total FPS
delta of −0.01 to +0.15. The walk p99 improves while the single
worst recorded frame grows from 231 to 419 ms.

Standing has no dynamic entity geometry. It advertises the same
24,624 solid vertices through 29 E or 31 H draws per frame. Solid
and translucent wall time account for 0.56 ms/frame of the
0.59 ms/frame renderer increase, and five-second median FPS is
44.90 versus 44.43. GUI time is essentially flat. The standing
frame difference deserves monitoring, and the capture does not
attribute it to texture-coordinate conversion. Keep H in dev for
the measured conversion saving. The whole-frame gain is small,
with standing pacing and hardware visuals still open for acceptance.

### Stage dynamic entity glint slices in one lock

The H walk's dynamic pass makes 4.58 vertex buffer locks per frame.
Its cumulative glint counters rise by 15,150 batches over roughly
4,400 observed frames. Most of those batches use a separate lock
in `legacy/glint.rs`. Base geometry already shares one staged
upload per phase. Horizon's wgpu `gfx/entity_batch.rs` reuses a
combined stream and draws ordered ranges. The DX9 trial applies the
shared-buffer idea to the foil pass while preserving its sequence.

In dev SWVP dynamic phases, collect references to drawable glint
slices in the current order, then write them directly under one
transient VB lock. `device.rs` reuses the existing DISCARD and
NOOVERWRITE ring, upload counters and generation-checked tokens.
`geometry.rs` validates each slice's quad alignment and the total
before allocation. Each draw keeps its original mask, foil texture,
blend, depth state and tight 16-bit index range. The entire foil
stage still follows the base draws. Hand, HUD, static entities and HW
VS2 use their previous foil submission.

The maximum native payload is the existing quad ring capacity, below
2 MiB. The temporary list has eight inline slice descriptors and at
most one descriptor per complete quad. It retains no vertex copy
or COM object. A single drawable batch, oversized or unallocatable
slice list, or failed non-device-lost lock uses the existing per-batch
draws. A device-loss error uses normal frame recovery. The staging
token has a generation and a range and holds no new native resource.

The diagnostic line adds `glint_groups_total` and
`glint_locks_saved_total`. Compare the dynamic VB lock count and
the dynamic submit span to H walk, plus vertices, draw counts,
frame-time percentiles and visible glint on enchanted equipment.
Standing is the frame-pacing control. The CPU fixture checks
complete slices, limits and tight ranges at a non-aligned ring base.

### Windows 7 packages for dynamic glint staging

[Run 45651997606](https://github.com/Mamsikas/horizon-legacy/actions/runs/45651997606) built I
at `4912a445d900684a4af56a3cd6b238848140e8ff` on `dx9-dev`.
Both builds passed the Win7 import audits, 15 import-policy tests
per architecture, and the DX9 CPU resource and embedded SM2 tests.
Local client checks passed for dev x64 and x86 and ordinary x64.
The DX9 host suites passed 35 dev and 33 ordinary tests. A separate
CPU replay of the renderer foil path used a mock device to check
the same ordered states, masks and payloads with a skipped page,
a capacity fallback, a failed lock, and device loss.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| I x64 | [15042014477](https://github.com/Mamsikas/horizon-legacy/actions/runs/45651997606/artifacts/15042014477) | `5f32f0afc72ca872e3064848ea6cc274f492f9082b39d6d148e0f41e643d8252` |
| I x86 | [15043635529](https://github.com/Mamsikas/horizon-legacy/actions/runs/45651997606/artifacts/15043635529) | `6b01c77a3fdbf2349d684497f0873a4659ff3fc072d09b796e959fc510045540` |

Use the H recordings as the controls for I x64. Record the same
300-second walk and 180-second standing with `latest.log`. In H,
the five-second windows ending near 36, 121 and 182 seconds make
31–32 dynamic VB locks per frame. Near 121 seconds the dynamic
pass takes 20.83 ms/frame. Compare similar glint workload and the
new lock counters together with submit wall time. Verify enchanted
items and armor on the native GMA device. Native frame times,
visuals, resize and Reset checks on GMA and HD4570 remain hardware work.

### GMA dynamic glint staging result and rollback

The two attached I captures start at 23:44:48 and 23:51:24 local
time on November 25. Both match the profiler start lines in
`I.log`, which identifies clean I x64 at the SHA above. The GMA3150
Chell 1.8b HAL SWVP, RGB565 and 1024×600 setup and recorded options
match H. Use those two captures rather than the other profile
start in the same log. There are no DX9 GPU timestamps.

| GMA metric | H | I |
| --- | ---: | ---: |
| Walk seconds / frames | 298.846 / 4510 | 300.250 / 4487 |
| Walk FPS | 15.091 | 14.944 |
| Walk DX9 wall, ms/frame | 48.930 | 49.430 |
| Walk solid wall, ms/frame | 28.726 | 29.169 |
| Walk dynamic entity convert wall, ms/frame | 3.790 | 3.829 |
| Walk dynamic entity submit wall, ms/frame | 3.621 | 3.545 |
| Walk dynamic native pass wall, ms/frame | 7.675 | 7.677 |
| Walk dynamic VB locks/frame | 4.582 | 1.274 |
| Walk dynamic indexed draws / NumVertices per frame | 5.98 / 8,630 | 6.13 / 8,641 |
| Walk dynamic vertex uploads, bytes/frame | 276,172 | 276,524 |
| Walk frame p50 / p95 / p99, ms | 64.56 / 98.69 / 111.36 | 64.73 / 101.28 / 130.85 |
| Walk slowest 1% mean, ms | 140.93 | 154.77 |
| Walk single longest frame, ms | 418.59 | 219.76 |
| Standing FPS | 39.979 | 39.420 |
| Standing frame p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [40,50) |
| Standing slowest 1% mean, ms | 47.34 | 51.67 |

Native whole windows cover 4,423 H and 4,444 I walk frames, with
zero recorded COM failures or aborted frames. Between I's first
and last complete snapshots, 584 glint stage groups skip 14,759
locks across 4,397 frames. The 36-second and 182-second windows
stay near 31 glint batches/frame and go from about 32 VB locks to
2. At 36 seconds dynamic wall falls from 12.62 to 12.04 ms,
with higher submitted geometry in I. At 182 seconds it grows
from 9.63 to 11.48 ms, alongside more submitted vertices.
The windows ending near 121–123 and 267–269 seconds improve
while submitting fewer vertices. These window pairs show the
lock mechanism and variable workload. They cannot isolate latency
inside the lock or the remainder of the driver pass.

The overall submit saving comes mainly from the first 30 seconds.
Over seconds 30–295 the submit measurements are 3.647 and 3.669
ms/frame. On common 0–295-second windows, omitting any one
15-second segment gives a submit delta of −0.10 to +0.03 ms/frame,
a DX9 delta of +0.32 to +0.59 ms/frame and an FPS delta of −0.19
to −0.08. Solid wall accounts for much of the renderer difference.
Standing submitted zero dynamic vertices and zero dynamic locks
in both builds. The captures cannot attribute its slowdown to glint.
Restore the H code. The experiment reduced native locks substantially
and did not show a sustained timing gain to justify adoption.

### Reuse draw state when only the base texture changes

The H standing translucent pass averages 253 render, 276 sampler and
368 texture-stage cache probes per frame. Its corresponding native
setter counts are 3, 0 and 0. On walk, the solid pass averages
83, 91 and 121 probes and the GUI averages 364, 397 and 554.
These counters identify CPU work between adjacent draws even when
native state changes are already deduplicated. The next experiment
changes that work without changing draw order or geometry.

In `horizon-client-d3d9/src/device.rs`, the dev SWVP path binds
stage zero and reuses already applied settings when the preceding
successful `DrawState` and auxiliary texture match exactly.
Scissor, hurt overlays and glint use the full setup. Filter and mip
selection come from the same DrawState and caps. Anisotropy changes,
new frames, depth clears and scaled-target transitions invalidate
the existing key as before. The complete key is recorded after
successful native calls, so failures cannot enable the shortcut.
The ordinary and HW VS2 paths keep the full setup when a key changes.
There is no extra retained state or cross-frame reuse.

`submit_profile.rs` counts `base_texture_only` by pass, alongside
actual SetTexture, the three probe groups and existing draw counts.
Use H walk and standing as controls. Compare the native probe and
bind counts, geometry, pass wall and frame tails. The experiment
reduces CPU-side checks. It uses the existing transparency order
and alpha behavior.

### Windows 7 packages for texture-only state changes

[Run 45661402530](https://github.com/Mamsikas/horizon-legacy/actions/runs/45661402530) built J
at `2499512de794dc242c91334b59b3fac565356315` on `dx9-dev`. Both packages
passed the Win7 executable import audit, 15 import-policy tests per
architecture, and the CPU resource and embedded SM2 tests. Local
Win7 client checks passed for dev x64 and x86 and ordinary x64.
The host passed 34 dev and 32 ordinary DX9 tests.

A CPU replay of both live state routines matched 98,304 modeled
native state snapshots with identical texture-bind counts. The
trace covers SWVP and HW VP, two or three texture stages, pixel
and fixed-function fog, auxiliary texture replacement, hurt and
scissor, glint, invalidations and anisotropy changes. A separate
failure case checks that an unsuccessful bind cannot publish
a reusable key. Driver time, rendering and Reset behavior
remain native hardware checks.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| J x64 | [15046843298](https://github.com/Mamsikas/horizon-legacy/actions/runs/45661402530/artifacts/15046843298) | `7a801d6f59884903ad5ed0291f17fcf4d1ca91622170510305b9685e6e3aa807` |
| J x86 | [15045798884](https://github.com/Mamsikas/horizon-legacy/actions/runs/45661402530/artifacts/15045798884) | `79fc75ce6f0793b8b7ce2b37c37526c6383dff495a37996a1072e0e08afe4bc8` |

For GMA compare with the existing H x64 walk and standing. Record
the same 300-second walk and 180-second standing on J x64 and
include `latest.log`. Use `base_texture_only`, cache probe counts
and actual texture binds to validate the mechanism. Compare pass
wall times and frame distributions. Native smoke on HD4570 and
native GMA visual checks remain open.

### GMA texture-only state reuse result

`J.log` identifies clean J at `2499512de794dc242c91334b59b3fac565356315`.
It matches both profiler starts on November 26 (UTC+7), at 00:40:59
and 00:44:54. H and J used the same x64 toolchain, Chell 1.8b GMA3150
HAL SWVP, FFP32, PS2, 1024×600 RGB565 and recorded options.

| GMA metric | H | J |
| --- | ---: | ---: |
| Walk seconds / frames | 298.846 / 4510 | 300.341 / 4584 |
| Walk FPS | 15.091 | 15.263 |
| Walk DX9 wall, ms/frame | 48.930 | 48.525 |
| Walk solid / translucent wall, ms/frame | 28.726 / 3.295 | 28.570 / 3.224 |
| Walk entity / GUI wall, ms/frame | 8.386 / 4.482 | 8.324 / 4.372 |
| Walk solid draws / DIP NumVertices per frame | 159.54 / 86,451 | 160.86 / 86,483 |
| Walk GUI render / sampler / TSS probes per frame | 364 / 397 / 554 | 154 / 168 / 248 |
| Walk GUI native SetTexture/frame | 36.10 | 36.28 |
| Walk frame p50 / p95 / p99, ms | 64.56 / 98.69 / 111.36 | 63.57 / 98.39 / 112.16 |
| Walk slowest 1% mean, ms | 140.93 | 141.87 |
| Standing seconds / frames | 180.293 / 7208 | 180.467 / 7137 |
| Standing FPS | 39.979 | 39.547 |
| Standing DX9 wall, ms/frame | 20.592 | 20.863 |
| Standing solid / translucent wall, ms/frame | 9.292 / 7.569 | 9.380 / 7.739 |
| Standing translucent render / sampler / TSS probes per frame | 253 / 276 / 368 | 11 / 12 / 16 |
| Standing translucent draws / DIP NumVertices / SetTexture per frame | 26 / 20,084 / 23 | 26 / 20,084 / 23 |
| Standing p50 / p95 / p99 buckets, ms | [20,25) / [30,40) / [30,40) | [20,25) / [30,40) / [30,40) |
| Standing slowest 1% mean, ms | 47.34 | 46.33 |

J takes its shortcut 22 times per standing frame in translucent,
13.13 per walk frame in translucent and 19.28 in walk GUI. On the
first 295 s of walk, dropping any one 15 s segment gives a DX9
delta of −0.68 to −0.05 ms/frame. GUI improves in 17 of 19 blocks,
by 0.11 ms/frame overall. Shared prepare also falls 0.18 ms/frame.
On the common 180 s of standing, dropping any 15 s segment gives
+0.16 to +0.39 ms/frame in DX9. The opposite directions and mostly
identical native rendering workload leave the performance effect
inconclusive. Restore H as the reference for paired retesting.

Complete windows cover 7,009 H and 6,926 J standing frames and
4,423 H and 4,542 J walk frames. They have zero COM failures or
aborted frames. The render thread executes for 94.1% of wall time
on J walk. Its 71 solid samples have 1,856 ms of CPU time in
2,024 ms of wall time, with coarse Win7 accounting. The recordings
do not supply GPU timestamps or a split between SWVP and driver CPU.

### Single-run standing comparison

Start from clean source `e8387600324b220136c3a23c39033c67d61cc356`.
On the dev SWVP build, use `/profiler start client` in a demanding
server standing scene after terrain settles. The dev diagnostics are
enabled by default. Keep the same camera and settings until the
ordinary capture-saved message appears in chat after about 600 seconds.
Send the resulting `.hzperf` and `latest.log`. The capture uses the
existing timer and leaves call-stack sampling off for this run.

Each trial runs for 120 seconds in eight 15-second intervals, in
the order A–B–B–A, B–A–A–B. Each interval gives the renderer two
seconds of warmup and 13 seconds of measurement. A uses the H
rendering strategy. B applies one experiment. The renderer returns
to A when the capture ends. The capture adds a mark at each
transition. Logs close counter windows before changing their labels
and report the arm, trial and warmup status.

| Seconds | B experiment | Activation and work counters |
| --- | --- | --- |
| 0–120 | Dense solid index windows from `31d02267b6` | `solid_draws_saved`, `solid_extra_vertices`, DrawIndexedPrimitive, IB uploads |
| 120–240 | Solid face-group bounds from `bf9a027a41` | `solid_face_groups_culled`, visible plans, draws and vertices |
| 240–360 | Cross-frame sampler and TSS reuse from `4e9eddda3b` | `sampler_history_frames`, native SetSamplerState and SetTextureStageState |
| 360–480 | Ordered dynamic glint staging from `4912a445d9` | `glint_locks_saved`, dynamic draws, indexed vertices and LockVertex |
| 480–600 | State reuse on base texture changes from `2499512de7` | `base_texture_only`, state probes and native texture binds |

The first-upload arena trial `9d042bbfa4` needs fresh section
arrivals. It belongs to a separate loading comparison. The static
VB pool remains its own allocation experiment. Current material
packing, shadow codecs, atlas UV and base entity staging are common
to A and B. The suite measures the five changes separately.

The dense arm keeps the historical caps and density rules, with a
cached IB budget of at most 4 MiB and one sixteenth of the mesh
budget. It releases test IBs on leaving the arm. Face bounds add
168 bytes per section with solid geometry in dev SWVP. Both arms
prepare bounds before the test, so this run measures use of the
bounds with loaded sections. The exact mask is part of the solid
plan stamp. The sampler arm retains successful numeric slots in
the existing cache through Present. Reset, presentation rebuild,
cancellation and switching out of the arm invalidate that history.
Glint writes into the existing transient ring and maintains mask
and draw order. The base-texture shortcut uses the same successful
state and auxiliary texture checks. These trials preserve the
graphics settings and rendering inputs.

`benchmark.rs` defines the schedule. The DX9 device and submission
collector own resource and counter handling. The legacy renderer
gates the terrain and glint paths. The client capture adapter
supplies the existing deadline, marks and chat completion. Hardware
VP and ordinary packages use their usual profiler flow.

Compare the four adjacent A/B interval pairs for each trial, using
complete labeled measurement windows and actual frames. Check the
target counters, submission wall time, periodically sampled thread
CPU time, and frame-time distributions from the capture. Whole
histogram buckets are the available quantile precision in some
standing captures. Check geometry and activation counts alongside
each timing, plus native errors and visuals. Zero activations leave
that trial untested in the scene. Inconsistent differences stay open
for retest. Stage wall timings retain driver work and possible GPU
waits.

### Windows 7 packages for the standing comparison

[Run 46122344726](https://github.com/Mamsikas/horizon-legacy/actions/runs/46122344726)
built both packages at `4c6063ca8fee344f8dd7838e4cbd82520a572d11`
on `dx9-dev`. The renderer suite is in
`154c65e7d6c13a14e1ac63d6a1af50eb7dcd4e15`. Both jobs passed
the Win7 executable import audit, 15 import-policy tests per
architecture and CPU resource and embedded SM2 validation.

| Package | Artifact | GitHub ZIP SHA256 |
| --- | --- | --- |
| x64 | [15254388463](https://github.com/Mamsikas/horizon-legacy/actions/runs/46122344726/artifacts/15254388463) | `62ad97a272e594152e64d62ffbe84673452937ecbb32b6b89543b67dec255eaa` |
| x86 | [15255505615](https://github.com/Mamsikas/horizon-legacy/actions/runs/46122344726/artifacts/15255505615) | `028daf23e9dfeb019f8add235adc5222696494eb92f35321a6e810c792e2b867` |

Local Win7 client checks passed on x64 and x86 in both dev and
ordinary configurations. The DX9 host tests passed 38 in dev and
35 in ordinary mode. CPU checks covered the exact interval balance,
old-label log closure and sampler state at arm transitions, dense
indices and budgets, padding at face-clip edges, staged quad limits,
and embedded fog, hurt and VS2 contracts. A synthetic log checked
classification of complete native windows and warmup exclusion.
Native standing timing and visual checks on GMA3150, along with
HD4570 and native device-lifecycle smoke, await hardware.

### Three paired standing captures on Atom N455

The three November 28 recordings contain the complete 600-second
suite, with 80 phase marks and normal automatic stops in each.
The suite marks match the Win7 dev package above. The capture
metadata reports Atom N455, the 7601.28064 OS build and x64.
The source SHA, adapter, driver and native counters require the
matching diagnostic log. The one-second client samples report 81
chunks throughout and 52–69 entities across runs.

| Capture (UTC in file name) | Frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms |
| --- | ---: | ---: | ---: | ---: |
| `profile-20261128-140233Z.hzperf` | 9,930 | 16.549 | 59.77 / 64.82 / 68.66 | 79.71 |
| `profile-20261128-141611Z.hzperf` | 9,953 | 16.588 | 59.18 / 66.13 / 69.86 | 79.06 |
| `profile-20261128-145004Z.hzperf` | 10,022 | 16.702 | 58.99 / 64.05 / 69.11 | 84.13 |

All 29,905 frames are over the live slow-event threshold and are
present in sequence, matching the frame summary counts and wall
totals. Frame distributions use those records within measured
intervals, excluding the warmup and using the marks as boundaries.
Pass means use the two complete five-second span blocks per slot.
Each experiment has 12 adjacent A/B pairs across three sessions.
The pass numbers are elapsed wall time, with driver and possible
GPU waits included. No hardware GPU timing is present.

| Candidate B | Target pass A → B, ms/frame | Target quicker in pairs | DX9 Δ, ms/frame | FPS A → B | Frame p50 / p95 / p99 A → B, ms | Slowest 1% mean A → B, ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| DenseIndices | Solid 22.766 → 22.796 | 5/12 | -0.023 | 16.631 → 16.638 | 59.59 / 64.78 / 68.04 → 59.65 / 64.77 / 68.47 | 71.87 → 72.06 |
| FaceBounds | Solid 23.010 → 21.736 | 12/12 | -1.317 | 16.583 → 16.892 | 59.27 / 64.62 / 91.44 → 58.57 / 64.14 / 66.57 | 99.53 → 67.91 |
| SamplerReuse | DX9 renderer 44.021 → 44.268 | 4/12 | +0.247 | 16.668 → 16.585 | 59.34 / 64.08 / 66.93 → 59.47 / 64.68 / 69.31 | 70.57 → 82.85 |
| GlintStaging | Dynamic entity submit 4.711 → 4.749 | 5/12 | +0.241 | 16.350 → 16.464 | 60.80 / 66.83 / 69.83 → 59.32 / 66.24 / 89.16 | 77.69 → 99.80 |
| BaseTextureReuse | Translucent terrain 1.267 → 1.237 | 12/12 | -0.367 | 16.545 → 16.801 | 59.23 / 66.09 / 70.11 → 58.69 / 63.95 / 67.00 | 80.87 → 69.32 |

FaceBounds gives the strongest effect. Solid improves by 1.06,
1.13 and 1.65 ms/frame in the three captures and in all 12 pairs.
Its median paired saving is 1.11 ms. Omitting any entire pair
keeps a mean saving of 1.05–1.35 ms/frame with equal pair weights.
Trimming the slowest 5% of solid spans within each slot preserves
a 1.22 ms/frame saving across the 24 slots. This is evidence for
the hot solid pass in a loaded, demanding scene. It still needs
native geometry counts and a visual check before adoption.

The pooled FaceBounds frame p99 includes 28 frames above 90 ms
in the A interval from seconds 124–135 of the third capture.
The median per-pair p99 delta is −1.02 ms. Full FPS deltas by
capture are +0.239, −0.013 and +0.703. In the second capture shared
HUD preparation grows about 1.02 ms/frame during B, alongside
the 1.13 ms/frame solid saving. The frame rate varies with that
additional work.

BaseTextureReuse takes 0.029 ms/frame off translucent terrain
with a lower value in all 12 pairs. GUI submit takes 0.027 ms/frame
less in 10 pairs. DX9 wall falls in all three captures and in 10 of
12 pairs. Its delta includes 0.168 ms/frame from solid. Both actual
texture-reuse counts and exact workload are needed to attribute
the total change. Shared HUD preparation also varies. The measured
translucent and GUI differences are small and repeatable here.

DenseIndices has nearly flat solid time and unverified activation
in the standing scene. SamplerReuse loses 0.247 ms/frame in DX9 on
the pooled measurement. GlintStaging takes 0.037 ms/frame more in
dynamic submit while the mean client FPS rises. Shared HUD
preparation falls 0.679 ms/frame, larger than the DX9 change.
Each glint test has a cluster of >90 ms frames around second 381
in its first B interval, involving both solid and entity stages.
The pass timings leave the cause and lock savings open. These three
variants remain diagnostic candidates.

Read the already-recorded logs by the suite labels to verify
the caps, workload and activation and check HRESULT failures.
The next candidate should use FaceBounds as the main change.
The base-texture reuse path warrants a combined check after its
native activation and the face culling geometry are verified.

### Four-arm standing suite with solid clusters

The previous standing captures put the renderer at about 43 ms/frame
with FaceBounds active. Reaching 20 FPS from about 59 ms/frame
requires roughly 9 ms/frame across the frame. The solid pass is the
largest measured DX9 stage, at about 22 ms/frame.

In the three earlier captures, 88 frames exceeded 90 ms. Median solid
time in those frames was 38.8–39.6 ms by capture, compared with
22.4–22.8 ms in frames of 58–62 ms. Entity draw was likewise
20.1–20.6 ms versus about 13 ms. The client frame loop computes its
`cpu_ms` field from elapsed time minus `last_wait`. That leaves waits
inside the passes in the field and motivates the separate HAL and
thread CPU samples.

This dev suite uses the meshlet principle of precomputing bounds for
groups of primitives. DX9 stores bounds on contiguous solid material
packets during the existing mesh conversion. Each section has room for
128 bounds (3 KiB), with up to eight clusters per packet and at least
64 quads per full cluster. While planning solid draws, packets near
the screen edge can lose clusters wholly outside a padded frustum.
Ranges use the original arena vertices and keep interior gaps inside
each originally contiguous draw. The plan compares exact clipped
ranges plus section revisions and the device generation. Incomplete
GPU residency takes the original unclipped draw path for that frame.
The cluster principle is described by [meshoptimizer](https://github.com/zeux/meshoptimizer#cluster-culling).

| Arm | Face bounds | Solid clusters | Base texture reuse |
| --- | --- | --- | --- |
| A | Yes | | |
| B | Yes | Yes | |
| C | Yes | | Yes |
| D | Yes | Yes | Yes |

Use the audited dev SWVP client, warm up the fixed server standing
location, and run `/profiler start client` three times from the same
position and view. Settings stay fixed. Each capture completes in 600
seconds and reports the save in chat. The four 150-second blocks use
ABDC, BCAD, CDBA and DACB. In every slot the first two seconds are
warmup. Every arm gets 142 measured seconds across four slots. The
`DX9 benchmark` capture marks delimit intervals. Each capture should
travel with its DX9 log, which contains the build SHA and HAL caps.

Compare B with A and D with C for solid clusters. Compare C with A and
D with B for base texture reuse. Report all three repeats and the
combined D versus A result. The log records actual DIP ranges,
NumVertices, and an upper bound on vertices available to trim
(`solid_cluster_vertices_outside`). Base-texture reuse counts show
whether that branch was active. Also compare frame p50/p95/p99 and
slowest 1% with the pass times. Loading and serverwalk can be checked
separately when a steady-state candidate warrants a moving-scene test.

The same dev log probes DX9 timestamp/frequency/disjoint support.
Samples every 64 frames reaching the scene setup bracket the scene and solid
submission. Three query slots are polled from later frames with
`GetData` flags zero. GPU timestamp intervals can include gaps in the
command stream. On drivers with EVENT support only, the log gives the
wall interval between the last pending poll and first completed poll
when both exist, and an upper bound on observable completion age
otherwise. It reports unsupported when query creation is unavailable.
The sampled thread CPU durations measure CPU execution. Existing
resident and upload counters measure owned resources. Driver bandwidth,
hardware utilization, and VRAM residency still require other evidence.

All four arms use the same DX9 beacon and attached-model fixes.
Beacon and gateway walls repeat the actual sprite on V with caps-aware
sampling. The managed sprite cache is capped at 1 MiB of texels, is
dirtied by overlapping atlas patches, and follows the atlas lifetime.
Unsupported texture layouts use bounded strips, retaining depth and
alpha order. Block entity models, item frames and paintings use the
terrain near-column mask and client chunk presence. Check a coloured
beacon and glow, including from inside the beam, and approach a chest,
banner and item frame across the edge of the loaded view. A device
reset and a resource reload should retain the corrected rendering.

Source baseline `7e0858fe4fd44e32b3a8e14c3e23ab6ca976aa3b`.
The dev packages pin `0e34e63b200242eaa339b7b06d8a4cf6528990b0`
and use the existing Win7 ThinLTO workflow. The complete file list
is in the [diff from the baseline](https://github.com/Mamsikas/horizon-legacy/compare/7e0858fe4f...0e34e63b20).

Local Win7 compile checks passed for dev and ordinary x64/x86.
DX9 host tests passed 39 in dev and 36 in ordinary mode. The import
policy test suite passed 15 checks. A host exercise of the clipping
and beam math covered 4,096 combinations of contiguous and separated
draw ranges, clip borders, unknown bounds and negative UVs. A
synthetic capture validated marker and diagnostic window attribution.
The speed and visual checks still require native GMA3150, and
HD4570 has yet to run the package.

| Win7 package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46166249514/artifacts/15271334872) | `8887fb42a66d61d0b3164d287f3b70163548392f7e702c49f86fddb4d60b974e` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46166249514/artifacts/15271689898) | `f635d1ff1e370f8df8c970c43e0ac121a4185c696e3c364d8b2d8d43d94ed9cc` |

Both packages passed the Win7 executable import audit and the import
policy tests in [GitHub Actions](https://github.com/Mamsikas/horizon-legacy/actions/runs/46166249514).

### ABCD result on GMA3150

The three 600-second captures and their shared log pin clean Win7 x64
`0e34e63b200242eaa339b7b06d8a4cf6528990b0`, Chell 1.8b GMA3150,
software vertex processing and HAL rasterization. The captures stopped
normally and carry every one of the 29,861 frame records. The 28,263
measured frames omit the two-second warmup per slot. Complete native
windows agree with the capture slot counts within one frame, with zero
reported COM failures or aborted frames. Client health reports 81 chunks
throughout the measured windows.

| Capture (UTC in path) | D minus A FPS | D minus A renderer, ms/frame | D minus A solid, ms/frame |
| --- | ---: | ---: | ---: |
| `profile-20261128-182545Z.hzperf` | +0.130 | −0.679 | −0.776 |
| `profile-20261128-184928Z.hzperf` | +0.409 | −1.446 | −0.988 |
| `profile-20261128-190204Z.hzperf` | +0.223 | −0.753 | −0.791 |

| Arm | FPS | Frame p50 / p95 / p99, ms | Renderer / solid / planning, ms/frame | Solid DIP / NumVertices per frame |
| --- | ---: | ---: | ---: | ---: |
| A | 16.446 | 59.24 / 65.88 / 92.22 | 45.042 / 22.447 / 0.105 | 139.44 / 70,203 |
| B | 16.584 | 59.15 / 65.16 / 84.32 | 44.395 / 21.759 / 0.249 | 114.89 / 68,707 |
| C | 16.611 | 59.20 / 65.42 / 69.09 | 44.356 / 21.953 / 0.104 | 133.87 / 70,208 |
| D | 16.700 | 58.93 / 64.48 / 70.91 | 44.090 / 21.598 / 0.250 | 113.07 / 68,721 |

Frame timings use the full live records. Pass means use complete
five-second span blocks inside measured slots. Native call and vertex
counts come from complete labelled log windows. Pair D with A within
each of the 12 balanced blocks for a median +0.130 FPS, −0.554 ms of
renderer wall and −0.653 ms of solid wall. D improved FPS in 11 blocks
and solid wall in all 12. Native solid draw calls and NumVertices
also decreased in all 12, with paired median changes of −23 calls
and −1,486 vertices per frame. The median p99 change was −0.97 ms.
The large pooled p99 gap is sensitive to spike placement.

For clusters, pair B with A and D with C. Across the 24 differences
the median solid saving is 0.459 ms and the median planning cost is
0.144 ms. The median net saving is 0.316 ms, with 20 of 24 net
improvements. The bounds identify 5,980 removable vertices per frame
at packet ends before preserving interior gaps. The native reduction
averages about 1,500 vertices with roughly 21–25 fewer draws per frame
within each texture-reuse setting. This measures the count supplied to
DIP. The driver determines actual transform and rasterization work.

For base-texture state reuse, C versus A and D versus B save a median
0.018 ms per frame in translucent terrain across 24 differences.
The log shows one reuse in solid, five in translucent terrain and
occasional reuse in GUI. Unrelated solid and HUD variation makes the
whole-frame effect of that state change hard to isolate.

The HAL exposes EVENT queries. All 438 measured EVENT results were
already ready at the first poll two frames later, about 75–77 ms in
the arm medians. These are completion-age upper bounds. The captures
contain zero GPU timestamp intervals. Render-thread execution occupies
a median 97% of the logged standing windows. In the sampled Solid
intervals, aggregated CPU execution is 93–95% of the sampled wall
time by arm. Windows thread timing is coarse at individual pass scale.
That supports prioritizing CPU-side transformation and submission.
It leaves GPU time and memory bandwidth unresolved. Visual validation
on GMA and HD4570 is still pending.

### Use the measured combination on the fixed route

Dev SWVP gameplay enables both optimizations outside a labelled
standing comparison. The four arms remain selectable by the existing
600-second suite. The previous checks of contiguous clipped draws
covered packets already in draw order. Visibility supplies packets in
camera order, which can interleave ranges later merged by the arena
sort. The solid planner now sorts the full source ranges first and
trims the ends of each contiguous run. It retains gaps inside a run,
keeps each surviving range inside its original bounds and cannot add a
draw through trimming. Validate the changed planner on movement and
compare the sum of `terrain solid` and `terrain indices/cold draws`,
since the sort now belongs to the planning span.

The first EVENT `GetData` check now comes directly after the successful
Present for that sample. A pending result can be read again when the
next frame begins. `poll_frames=0` identifies the same-frame check.
The earlier check uses flags zero and starts no wait loop. Use the
recorded completion-age interval as a bound on queue completion.

On both the earlier ABCD package and the new dev package, use
`/profiler start client gpu` for the fixed serverwalk and
`/profiler stop client` after the same roughly 300-second route. The
suffix selects an ordinary client capture. The earlier package
supplies the A geometry and state reference outside its standing
suite. The new package uses the adjusted D. Keep the same warmup,
start, turns, settings and world where possible. Save the client
capture and matching `latest.log` for each package. Compare complete
route segments, solid work, p95/p99 and cold section costs.

#### Audited Win7 packages for the fixed route

[Run 46182713447](https://github.com/Mamsikas/horizon-legacy/actions/runs/46182713447)
built dev x64/x86 at `53e287bc560b8abc5dad1b81e554a67be4c9484c`. It passed the Win7
executable and COM import audits, 15 import policy tests and 36 DX9
CPU resource and shader tests on both jobs.

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46182713447/artifacts/15278369258) | `6eb0f16b2677ecdccead04d20abe87fa4e8becd08f89a25b7098f36b715c1b8f` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46182713447/artifacts/15278859401) | `f939c0c36d996c94f95dd85d600fd3a2afabd6bd4151c04bb9a06faa3378dd00` |

Local dev and ordinary Win7 x64/x86 checks passed, with 40 dev and
36 ordinary DX9 unit tests. The host planner check exercised 16,384
combinations of clipped ranges and shuffle orders. It verified the
draw-count limit, quad alignment, kept vertices and original draw
bounds. The moving performance and visual result require native
hardware.

#### Two fixed-route repeats on GMA3150

The two A captures and two D captures start on November 29. Match
their embedded UTC start times to the corresponding profiler lines
in `A.log` and `D.log`. Both logs identify clean Win7 x64 packages,
Atom N455, GMA3150 Chell 1.8b, HAL rasterization, software vertex
processing and RGB565. A used `0e34e63b200242eaa339b7b06d8a4cf6528990b0`.
D used `53e287bc560b8abc5dad1b81e554a67be4c9484c` with both optimizations
enabled in normal gameplay. The four captures stopped normally and
contain no benchmark arm switches.

| File (start UTC) | Seconds / frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid including plan, ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| `A1.hzperf` (06:07:43) | 298.314 / 4,559 | 15.283 | 62.26 / 101.69 / 153.86 | 191.67 | 48.45 / 29.30 |
| `A2.hzperf` (06:15:36) | 302.020 / 4,607 | 15.254 | 64.06 / 100.44 / 139.90 | 167.01 | 48.39 / 29.40 |
| `D1.hzperf` (06:31:16) | 297.182 / 4,762 | 16.024 | 60.68 / 94.60 / 118.20 | 165.22 | 45.45 / 27.28 |
| `D2.hzperf` (06:36:49) | 298.472 / 4,905 | 16.434 | 60.23 / 92.89 / 105.48 | 122.20 | 44.63 / 26.96 |

FPS uses the total number of frames and elapsed capture time.
The frame percentiles use live frame records after checking
that every histogram bin from 50 ms upward contains the expected
number of events. All three reported ranks lie in those bins.
The mean duration of the slowest 1% is from the frame summary.
Maximum observed frame times were 442, 317, 407 and 177 ms in
capture order. D1 still contains an isolated long frame.

Across the two repeats, FPS is 15.27 for A and 16.23 for D
(+6.3%). DX9 wall time falls from 48.42 to 45.03 ms/frame.
Solid plus its planning and cold draws falls from 29.35 to
27.12 ms/frame, including an extra 0.24 ms/frame in planning.
The common first 295 seconds and the same comparison with the
first 30 seconds omitted both favor D. Across the four possible
A/D pairings, D reduces this combined solid time in 42–55 of 59
five-second windows. The elapsed route clock aligns those windows
approximately. The captures have no position markers.

Native windows strictly inside the captures have zero reported
failed calls or aborted frames. Solid submits 154.4 → 130.1
indexed draws and 82,683 → 76,046 NumVertices per frame.
Stream-0 bindings fall from 42.1 to 36.1. D's cluster bounds
identify 10,631 outside vertices per frame before intersecting
with resident ranges and preserving gaps. That number does not
measure the vertices still inside the submitted intervals.

GUI wall falls from 4.54 to 3.96 ms/frame. GUI draw calls per frame
also differ between the runs (32.7 → 17.6), with 8,013 → 8,049
primitive vertices and similar upload bytes. The route patch
preserves GUI command generation. The earlier same-process
standing suite recorded 14.1–14.3 GUI calls per frame in all
four arms. The cause of the different route HUD call pattern
is unverified, so the full FPS delta cannot be assigned to the
solid path. Entities take 7.18 → 6.96 ms/frame and shared
preparation 9.02 → 8.91 ms/frame. Leave the measured combination
enabled in dev SWVP as the baseline.

D has 150 EVENT samples inside the measured windows. All are
pending immediately after Present and ready at the next frame
start. By repeat the median pending age is 0.623 and 0.620 ms,
and the median completion upper bound is 17.33 and 17.10 ms.
A's first poll was two frames later, making its upper bounds
incomparable. These intervals bound end-of-queue completion
after the query issue. The GMA captures supply no GPU timestamps.
The render thread executes for about 94% of D's logged frame
windows. Sampled solid thread execution is about 90% of its
elapsed wall in D across the repeats. Coarse Windows CPU sampling
does not distinguish driver CPU from software vertex processing.
Use the solid CPU work as the next target. Hardware image and
device-lifecycle checks are still pending.

### Standing suite for large clipped gaps

Keep the measured dev SWVP route combination in all arms. That
combination includes face bounds, solid cluster clipping and
base-texture state reuse. The new `SolidGaps` suite varies how
a contiguous arena draw handles a large fully clipped interval
between surviving quad ranges.

| Arm | Minimum skipped vertices per extra indexed draw |
| --- | ---: |
| A | Keep the full interval from first to last surviving quad |
| B | 1,024 |
| C | 512 |
| D | 256 |

Each gap spans only trimmed packet ends or completely clipped
packets, after intersecting with their resident slices. The
existing arena order, batch material, fog class and surviving
quad order are preserved. Consecutive ranges from different
original draws are still independent. The loop considers only
interior gaps represented by the existing cluster windows.
GPU buffers, shader inputs and upload work are shared with the
baseline. The additional plan entries are bounded by the number
of clipped parts, with at least the threshold's worth of removed
vertices per split. The diagnostic totals add eight bytes per
batch. Changing thresholds invalidates the saved solid plan.
Device reset and section revisions still invalidate the ordinary
geometry and visibility generations. Normal gameplay uses A.

Run `/profiler start client` in the warmed heavy server standing
position, holding the same camera and HUD throughout. The existing
balanced 600-second schedule runs all four arms and saves the
capture automatically. Repeat three times and attach the three
captures and the matching log. The markers identify
`trial=SolidGaps` and the threshold. Use complete measured windows.
Compare `solid_gap_draws_added` and `solid_gap_vertices_removed`
with the native totals and the sum of solid and planning wall.
If a threshold never splits, it provides no performance comparison.
Check surviving terrain near the screen edges and compare p95/p99.
Reserve another route comparison for a threshold with a repeatable
gain in the standing suite.

#### Audited Win7 packages for SolidGaps

[Run 46235864562](https://github.com/Mamsikas/horizon-legacy/actions/runs/46235864562)
built both dev packages at `1b2e03b6d96761a39508ee54e54fa3a79d7d8c58`.
Both builds passed the executable and COM import audits,
the 15 import policy tests and the 36 CPU resource and shader tests.

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46235864562/artifacts/15300089437) | `88fa04c397b1ed6293380c1f23e9911c6a5f1ffee626e292ad96c5d75ccce8ef` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46235864562/artifacts/15300189605) | `8f98a71e9102fd27ff17b5cb67a97e29080f82693507a2a026bc8e9a944d6d5f` |

Local dev and ordinary Win7 x64/x86 checks and 41 dev DX9 unit
tests passed. The host planner check exercised all four arms
over 4,096 shuffled sets of clipped ranges. The A arm matched
the previous draw plan in every set. The other arms preserved
all kept quads, stayed within baseline ranges and reported the
exact draw and vertex deltas. Native timing and image results
remain to be measured.

#### SolidGaps results on Atom N455 and GMA3150

Three recordings starting at 08:03:22, 08:13:59 and 08:25:31 UTC
on November 29 match `latest (6).log` and clean Win7 x64
`1b2e03b6d96761a39508ee54e54fa3a79d7d8c58`. The log confirms Chell
1.8b HAL, SWVP and RGB565. Each run has 32 slot marks and a normal
stop after 600 seconds. All 28,571 live frame events are present.
After warmup the 27,060 measured frames match the native totals
exactly in every slot. Those totals report zero failed calls or
aborted frames.

| Arm | Added draws / vertices skipped per frame | Solid DIP / NumVertices per frame | Solid + planning / DX9 wall, ms | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A | 0 / 0 | 109.36 / 68,862 | 21.94 / 45.92 | 15.845 | 62.21 / 68.10 / 95.23 | 102.55 |
| B | 2.00 / 2,580 | 111.61 / 66,295 | 20.75 / 45.89 | 15.906 | 62.18 / 67.77 / 75.25 | 95.11 |
| C | 3.00 / 3,224 | 114.17 / 65,521 | 20.58 / 45.67 | 15.922 | 62.33 / 67.66 / 70.77 | 81.41 |
| D | 5.24 / 3,798 | 117.50 / 65,041 | 20.62 / 45.81 | 15.853 | 62.43 / 68.58 / 72.17 | 82.45 |

Frame distributions use the measured slot boundaries. Pass means
use complete five-second blocks. All three thresholds reduce solid
plus planning in each of the 12 paired blocks. C's median saving is
1.32 ms. In the same pairs C adds a median 1.14 ms to dynamic entity
submit, and DX9 wall falls only 0.18 ms. The dynamic entity submit
increase also occurs in all 12 pairs for B and D. Each arm submits
about three dynamic draws with 12,767 vertices and 408.5 kB of
transient VB upload per frame. Static entities submit 49 draws
and 8,784 vertices per frame. Those counts and upload sizes stay
nearly identical as the wall time changes. Pass wall includes
time inside the driver.
The measurements leave the cause of the shift unresolved.

C gains 0.088, 0.100 and 0.041 FPS in the three runs. Its pooled
p99 improvement is sensitive to where spikes land. The median
paired p99 improvement is 0.79 ms. D raises pooled p95 by
0.48 ms despite skipping more vertices. Keep A for gameplay and
carry C as the candidate if testing the split on the fixed route.

System CPU is 64.2–65.0% across the three captures, from the two
logical processors' busy time. Horizon alone uses 58.6–59.3% of
that same capacity. The render thread accumulates approximately
97% of a single logical processor's execution time in the native
log windows. The second logical processor shares an N455 core
with the first. The serial render submission uses one logical
processor at a time. All 426 measured EVENT
samples are pending immediately after Present and ready by the
next render. Median completion upper bounds are 17.3–17.5 ms
across arms. There are no hardware GPU pass timestamps.

In A and C, the dynamic pass makes two VB locks, two unlocks and
three indexed draws per frame. The state call counts agree as
well. The sparse combined dynamic intervals measure 10.60 →
11.48 ms of wall and approximately 10.5 ms of thread CPU in
both arms. Win7 thread accounting is coarse at this scale. A
follow-up should sample VB lock by DISCARD or NOOVERWRITE,
the copy, unlock and draw separately to locate the extra wall
time. The staged base batches also copy through a CPU scratch
buffer before upload. The existing `stage_quad_slices` accepts
their ordered slices and gives an independent candidate for
removing that copy.

#### Audited Win7 packages with the Direct3D 9 tab

Dev packages at `34f78f93b11612f178c2733a926a5ed6ad458f7c`
put both device settings in Graphics > Direct3D 9. Both
packages passed the executable and COM import audits and
the import policy and CPU resource tests. [Run 46244159468](https://github.com/Mamsikas/horizon-legacy/actions/runs/46244159468)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46244159468/artifacts/15302909494) | `2fdc39361d1c1c3a97d55a6268d7ab13fabf7e1916a88566d7fe51b6192d1198` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46244159468/artifacts/15304006573) | `603ead38541bcc3f5600fa5b54cf65bd222efa4e731762f06077fe258a7896ea` |

Local ordinary and dev Win7 x64/x86 checks succeeded. The
compact settings navigation test passed `cargo check --tests`
for Win7 x64. Its execution and menu appearance require a
native Windows run.

The owner confirmed the new tab on GMA3150.

### Compare solid gaps and direct dynamic entity uploads

The previous standing comparison found that splitting solid draws
at gaps of at least 512 culled vertices saves 1.36 ms/frame in solid
including planning. Around 1.11 ms/frame shows up in dynamic entity
submit while the geometry and API counts match. The next dev SWVP
standing suite tests that split and the existing slice upload path.

| Arm | Split solid at gaps of at least 512 vertices | Upload dynamic base batches from slices |
| --- | --- | --- |
| A | Off | Off |
| B | On | Off |
| C | Off | On |
| D | On | On |

All arms start from the measured gameplay plan with face bounds,
cluster clipping and base-texture reuse. The existing balanced
600-second schedule and warmup apply. The fields
`trial=EntityUpload`, `min_gap_vertices` and `direct_slices`
identify the new test. Normal gameplay in the comparison
package uses A.

Only staged dynamic base batches use the direct path. It collects
references to the same drawable page batches followed by sprite
batches and passes them to `stage_quad_slices`. This reserves the
same ring range and locks the existing transient VB once. Each
batch contributes the same bytes in sequence. Draw boundaries,
alpha order, state, foil and fallback drawing use the existing
submission code. The list uses inline storage for eight references.
Complete quads and the 16-bit ring limit bound it to 16,383
entries. A failure to allocate the list returns to per-batch
uploads. Reset and device loss use the existing VB and token
lifecycle.

The measured slots time one frame per 64-frame block, shifting the
sample offset to cover different positions in the ring's wrap
cycle. The same frames supply the existing sampled thread CPU
duration. The `D3D9 entity_submit` lines distinguish
`AfterSolid` from `AfterTranslucent` within the native dynamic
pass. They give sample counts, total ns and maximum ns for CPU
staging preparation, `Lock` with each flag, the copy inside the
lock, `Unlock` and the phase's first transient indexed draw.
These are wall durations that can include driver waits. The
existing D3D9 EVENT logging and native COM counts give context.
Successful shared staging groups and bytes count every measured
frame, with columns for packed CPU scratch and direct slices in
that order. Ordinary builds omit these timers.

Run three captures in the same warmed server standing scene
using `/profiler start client`. Keep camera, HUD and settings
fixed until the automatic stop and send the captures plus the
matching log. Check activation with the gap and staging counters.
Compare A/B and C/D for the solid split, A/C and B/D for direct
uploads. Compare complete windows for both phases, lock flag
mix, GPU completion and whole-frame wall and tail times. Use the
same visual check for entity textures, depth and foil.

#### Audited Win7 packages for EntityUpload

Dev packages at `91990789df1bd956420e5b67c0f7ce8a2c387a27`
passed the x64 and x86 executable and COM import audits, 15 import
policy tests and 36 CPU resource and shader tests. [Run 46247562894](https://github.com/Mamsikas/horizon-legacy/actions/runs/46247562894)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46247562894/artifacts/15305068859) | `70bf02ed94a4085b6326aeab133b35849f7819ff8f6f11d2f5fe213066bad614` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46247562894/artifacts/15305690808) | `d98b1ce30c40fc886eec9895402b82a21599ab2530a781eb2c4690d6d23d2092` |

Local ordinary and dev Win7 checks succeeded for both architectures.
The 42 dev DX9 unit tests include phase attribution and first-draw
sampling. A host check of the staging function with a recording
device compared vertex order, texture and state calls, ring ranges
and lock counts in 8,192 cases. It covered 7,223 staged cases and
969 common fallbacks, including missing atlas pages, empty ranges,
long slice lists, beams and capacity limits. Native pass timing
and image checks still require the GMA run.

#### EntityUpload results on GMA3150

The recordings starting 09:59:16, 10:09:42 and 10:25:12 UTC
match `latest (7).log` and clean Win7 x64
`91990789df1bd956420e5b67c0f7ce8a2c387a27`. All three use
GMA3150 Chell 1.8b HAL, software VP and RGB565. They stopped
normally with 29,414 live frame events. The 27,842 measured
frames match the native totals in every slot after warmup.
The measured windows report zero failed calls and aborted
frames. All windows report 81 chunks.

| Arm | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan / dynamic submit, ms/frame |
| --- | ---: | ---: | ---: | ---: |
| A | 16.246 | 60.56 / 66.51 / 89.80 | 96.92 | 44.36 / 22.07 / 5.12 |
| B | 16.346 | 60.31 / 66.53 / 77.88 | 90.14 | 43.90 / 21.03 / 5.89 |
| C | 16.305 | 60.61 / 66.50 / 70.72 | 81.31 | 43.86 / 21.93 / 4.88 |
| D | 16.458 | 60.05 / 66.00 / 69.61 | 81.56 | 43.54 / 20.97 / 5.66 |

Frame timings use the measured slot boundaries and pass means
use complete five-second blocks. In the first run C loses
0.238 FPS versus A alongside a 0.162 ms DX9 reduction and a
0.960 ms increase in shared HUD preparation. D loses 0.037
FPS with p99 rising 69.5 → 90.1 ms. In the other two runs
D gains 0.314 and 0.360 FPS. Across the 12 paired blocks D
cuts DX9 wall in all 12 and improves FPS in ten, with median changes of
−0.436 ms and +0.133 FPS. Median paired p99 improves by only
0.10 ms. The pooled tail difference is sensitive to spike
placement. Stationary results support keeping the split as
a candidate for the fixed route, where the number and size
of removable gaps can change.

Every measured frame stages one base group of about 391,900
bytes. C and D stage it directly. The native dynamic pass
continues to send about three indexed draws, 12,767 NumVertices,
two VB locks and 408.5 kB of payload per frame, including draws
outside shared base staging. Dynamic submit
falls in 12/12 A/C pairs and 11/12 B/D pairs, with paired median
savings of 0.193 and 0.234 ms. The combined sampled preparation
and copy time falls from 0.549 to 0.359 ms without the split
and from 0.573 to 0.350 ms with it. Copying inside the lock takes
longer with slices and the CPU consolidation copy disappears.
Use C for normal dev SWVP gameplay. The labelled suite keeps
all four arms for diagnosis.

| Arm | AfterSolid sampled frames | Prepare and copy, ms/frame | VB Lock total, ms/frame | First indexed draw, ms/frame |
| --- | ---: | ---: | ---: | ---: |
| A | 104 | 0.549 | 0.016 | 2.798 |
| B | 109 | 0.573 | 0.017 | 3.448 |
| C | 108 | 0.359 | 0.015 | 2.707 |
| D | 107 | 0.350 | 0.016 | 3.359 |

The first indexed draw accounts for about 0.65 ms of added wall
time when the solid split is active in either upload mode. The
first run skips 644 vertices per frame and the first draw changes
little. Runs two and three skip 3,224 per frame and first-draw
wall rises by 0.72–1.07 ms. Both Lock modes take microseconds.
Unlock totals range from 0.007 to 0.010 ms per sampled frame.
The log has no AfterTranslucent samples or staged groups in this
scene. These timings locate the added wall in the submission
call. They include SWVP and any time inside the driver, including
potential waits. All 435 EVENT samples are ready by the next
render after a pending same-frame poll. The driver supplies no
pass timestamps to distinguish those costs.

The frustum counters are exactly 5,980 outside cluster vertices
and 16 culled face groups per frame in every arm and run. The
gap counts describe the resident draw plan after its ranges
have been sorted and merged in arena order. Between runs one
and two the log records 12 arenas, then zero, then a reload
and six more compactions (7 → 13). The split opens one internal
gap in run one and three gaps in the other runs. A submits
about 65,961, 68,606 and 68,490 NumVertices. B stays near
65,200–65,600 in all three. A different residency layout
changes the work inside the bounds even with the same frustum
selection.

Use comparisons within each capture. Static entity batches submit
five draws per frame in the new suite and 49 in the previous suite,
for the same 8,784 vertices. The new arms share the five-draw
layout. Cross-suite FPS comparisons include that static entity
difference.

For a movement check, `/profiler start client gpu` uses A in
`91990789df1bd956420e5b67c0f7ce8a2c387a27` and C in the
new dev package. Stop at the end of the same route with
`/profiler stop client`. Match the dynamic vertex counts and
upload payload in the logs before comparing submit time.

#### Audited Win7 packages with direct uploads enabled

Win7 dev x64 and x86 at `3cc071d65934d9e4da8ac8fca0f84eae53d12688`
passed the executable and COM import audits, 15 import policy tests
and 36 CPU resource and shader tests. [Run 46254445891](https://github.com/Mamsikas/horizon-legacy/actions/runs/46254445891)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46254445891/artifacts/15307318776) | `57a6001e1d9279c7d8c7b18e043aa31b73b84d94276ca63e9170440a8bd5b5ed` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46254445891/artifacts/15308168005) | `d2c620ca2abacb979aefe6142cfc5267a877dc641bc0b323121b2a5e2df020df` |

Local ordinary and dev Win7 checks and all 42 dev DX9 unit
tests passed. The host selector check covers both VP modes,
unlabelled gameplay and every slot of the 600-second schedule.
The startup log reports `direct_entity_slices=true` for dev
SWVP when the staging path is available.

#### Repeated GMA3150 route with direct uploads

`A1 (2).hzperf` and `A2 (2).hzperf` match the clean
`91990789df1bd956420e5b67c0f7ce8a2c387a27` baseline.
`C1.hzperf` and `C2.hzperf` match the clean
`3cc071d65934d9e4da8ac8fca0f84eae53d12688` candidate. The logs
confirm x64, Chell 1.8b HAL, software VP and RGB565. Both
builds use the solid plan without the 512-vertex split on the route.

| Capture start UTC | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan / dynamic submit / static submit, ms/frame |
| --- | ---: | ---: | ---: | ---: |
| A1 11:35:05 | 16.233 | 60.17 / 92.94 / 110.09 | 151.36 | 45.20 / 26.67 / 3.18 / 0.96 |
| A2 11:43:00 | 16.056 | 61.26 / 94.15 / 111.91 | 131.65 | 45.70 / 27.34 / 2.88 / 0.98 |
| C1 11:50:13 | 16.186 | 60.10 / 93.41 / 114.43 | 163.11 | 45.26 / 26.99 / 3.17 / 0.63 |
| C2 11:59:45 | 16.370 | 59.73 / 92.65 / 117.09 | 138.94 | 44.77 / 27.00 / 2.79 / 0.63 |

Each capture lasts 297–303 seconds. The slow-frame records
reconstruct the exact frame quantiles above 50 ms. Five-second
windows align by elapsed time and lack route-position markers.
All complete native windows inside those captures report zero
failed calls and aborted frames.

Across repeated routes, C gains 0.13 FPS and 0.44 ms of DX9 wall
time with p99 4.34 and 5.19 ms higher in the two paired comparisons.
Dynamic submit declines 3.034 → 2.975 ms/frame and conversion
is steady at about 3.19 ms. Dynamic draws, locks, submitted vertices
and bytes are close across the recordings. Static submit accounts
for 0.34 ms of the DX9 difference. `StaticEntities` falls from
13–14 to 3–4 indexed draws per frame and from about 12 to 1–2
actual texture binds, with about 1,500 submitted vertices across
all four runs. There is no static batching change in the A/C diff.
The atlas assigns physical tile pages on first use, so the bind
counts are consistent with a different page layout after launch.
Keep direct uploads in dev SWVP for the repeated stationary
submit improvement. The route gives little evidence for a dynamic
submit gain and shows a worse tail whose cause is unresolved.
Across the common 30–295 s interval, p99 is 107.62 and 104.75 ms
for A versus 104.72 and 107.19 ms for C. Dynamic submit spikes
over 30 ms appear in A1 and C1 at similar elapsed positions. A2
and C2 show none in the recorded top spans. Whole-route p99 is
sensitive to the early section and varies across repeats.

Solid plus plan takes about 27.0 ms/frame, with 130–134 indexed
draws, 36–37 stream binds and 75–76k `NumVertices` per frame.
Median main-thread CPU execution is about 94% of its periodic
wall interval. The HAL supplied zero GPU timestamps. 301 of 302
EVENT samples were complete by the next render, with one already
complete on its first poll. The sampling interval bounds completion
and supplies no GPU time for solid. Draw wall can include software
vertex processing, driver work and waits.

#### SolidPack standing experiment

| Arm | Split inside existing culled gaps | Pack solid ranges |
| --- | --- | --- |
| A | Off | Off |
| B | At 512 vertices | Off |
| C | Off | On |
| D | At 512 vertices | On |

All arms use the current dev SWVP entity upload and clipping
paths. This tests draw-call cost with exact vertex payloads.
After 16 reused frames, one job can copy the submitted ranges of
selected solid batches with at least four draws. It uses the
existing staging worker and the lossless CPU shadows. One immutable
FFP `SYSTEMMEM` VB holds their original quad bytes in range order.
Each packed batch uses one draw with the same transform, atlas page,
cutout, fog and lightmap. The original batch order is preserved.
The total `NumVertices` and triangle count are identical within
A/C and within B/D for the same plan. The split counters in D
describe its input plan before packing.

The VB uses up to 1 MiB within the existing mesh budget and caps.
At most 16 batches, 256 source shadows and 1,024 pieces are
considered per job, with up to 8 MiB of decoded source bytes and
1 MiB of staging payload. There is one in-flight job. A missing
slice, a busy worker, or an unavailable buffer uses the original
draws. Plan changes, unload, Reset and suite transitions invalidate
the result before use. `mesh/visible_pack.rs` tests exact bytes and
order across material-reordered arena slices and rejects gaps in
source coverage. The experiment runs during C/D only on dev SWVP.

On the GMA3150, use `/profiler start client` in the same warmed-up
heavy standing scene. Keep the position, camera and graphics
settings fixed for 600 seconds. It stops in chat. Repeat three
times and send the three captures and matching `latest.log`.
The `trial=SolidPack` markers identify the four arms. Compare C/A
and D/B in each recording. `D3D9 solid_pack` reports uploads,
stale jobs and resident bytes. In the Solid submit counters,
`solid_packed_vertices` and `solid_draws_saved` verify activation.
Use solid plus plan, full-frame p95/p99 and renderer wall for the
decision. The pack plan and upload spans report render-thread
rebuild wall time. `D3D9 solid_pack` includes cumulative staging
worker wall time and bytes, and maximum job time. The next route
check can follow a measurable standing result.

#### Audited Win7 SolidPack packages

Win7 dev x64 and x86 at `3a51a886821f23e1f150569282e060f5809d8ad5`
passed the executable and COM import audits, 15 import policy tests,
and 36 CPU resource and shader tests. [Run 46262915314](https://github.com/Mamsikas/horizon-legacy/actions/runs/46262915314)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46262915314/artifacts/15311561496) | `afd51c9c809545e644eda1e4cc22f4617ae18230dc27e29c8ce1b683bed1cda6` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46262915314/artifacts/15312205536) | `84fc08c57e91334c8293a78966a13f50599dedf4455a743514eccbfab451c037` |

Local Win7 ordinary and dev checks passed for both targets. The
renderer tests were cross-checked for both targets, and all 42
DX9 dev tests passed on the host. A host run of the SolidPack
byte-order test verified the packed vertex bytes through the real
lossless CPU shadow code. GMA3150 timing and the visual and reset
checks on D3D9 hardware are pending.

#### SolidPack standing measurements on GMA3150

The three captures beginning at 13:07:34, 13:19:34 and 13:30:34 UTC
match `latest (5).log` and clean x64 `3a51a886821f23e1f150569282e060f5809d8ad5`.
They use Chell 1.8b, HAL SWVP, RGB565 and 81 resident chunks in the sampled
intervals. They stopped normally with 30,388 frame records and 28,788
measured frames. Native presented counts match every measured slot.
All measured windows report zero aborted frames and failed COM calls.

| Arm | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan, ms/frame | Solid DIP / NumVertices per frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| A | 16.692 | 58.28 / 65.40 / 92.07 | 99.74 | 43.38 / 21.99 | 116.81 / 68,686 |
| B | 16.901 | 58.09 / 64.38 / 69.59 | 84.25 | 42.79 / 20.46 | 119.45 / 65,458 |
| C | 16.911 | 58.28 / 64.27 / 68.43 | 75.84 | 42.84 / 21.32 | 74.93 / 68,682 |
| D | 17.067 | 57.81 / 63.05 / 67.92 | 79.41 | 42.51 / 20.35 | 77.84 / 65,552 |

The packing counters account for 43.97 and 43.50 avoided draws per
frame in C and D. Small differences in the unmodified plan counts
explain why pooled DIP and `NumVertices` differences vary slightly
from the modeled changes. B and D split three ranges per frame and
remove 3,224 vertices. Every packed draw retains the exact ordered
bytes of its input ranges. Across the three captures the worker builds
51 buffers with zero rejected or stale results. It decodes 102.31 MiB
cumulatively, taking 29.3 ms per job on average and 42.7 ms at most.

| Paired change | Median FPS delta | Median DX9 delta, ms/frame | Median solid plus plan delta, ms/frame | Median frame p99 delta, ms |
| --- | ---: | ---: | ---: | ---: |
| B − A | +0.016 | −0.254 | −1.327 | −0.316 |
| C − A | +0.148 | −0.535 | −0.611 | +0.252 |
| D − B | +0.152 | −0.333 | −0.244 | −0.978 |
| D − A | +0.247 | −0.532 | −1.572 | −0.262 |

The pairs are the four balanced 150-second blocks in each of the
three captures. D reduces DX9 wall in 11 of 12 against A and 10 of 12
against B. D improves FPS in the first two captures by 0.44 and 0.76,
then loses 0.07 FPS in the third with p99 rising 65.69 → 71.54 ms.
The pooled p99 difference is dominated by uneven spike placement.
In the third capture C takes 43.60 ms in DX9 versus 42.86 for A.
Dynamic submit increases by 1.21 ms while solid plus plan improves
by 0.37 ms. Native dynamic counts across all arms stay at
three indexed draws, two locks, about 12,767 vertices and 408.5 kB
of payload per frame. The B/A and D/A split pairs show median
dynamic submit increases of 1.18 and 1.10 ms. The sampled first
dynamic indexed draw takes 2.49 / 3.37 / 2.77 / 3.33 ms in A/B/C/D.
The sampled VB locks total about 0.015–0.020 ms per sampled frame.
The D3D9 draw interval includes driver work and possible waits.
All 450 measured EVENT queries are ready by the next render, with
no hardware timestamp pass data. The captures leave the cause of
the extra first-draw time unresolved.

#### Route comparison with per-batch pack reuse

D stays a benchmark candidate. The four earlier five-minute A/C
routes show only 18 positive `solid_plan_reused` snapshots out of
239. The old pack waited for 16 consecutive reused whole plans.
The route candidate now tracks the exact ordered ranges of up to
16 eligible solid batches independently. A batch can finish its
16-frame warmup while another batch changes. A packed range stays
drawable across a plan rebuild only when its arena, material, fog
class and full ordered ranges still match. An in-flight result
undergoes the same validation before upload. A replacement must
save more draws on the current plan than the resident pack.

The renderer keeps one resident pack of at most 1 MiB within
the existing mesh budget, one bounded staging job, and at most
one new VB during replacement when the combined size fits. Job
attempts are spaced at least 120 frames apart. Unchanged candidates
do not keep launching identical jobs. The source and output sizes,
quad bytes and order, owner-thread upload, device loss handling and
ordinary renderer fallback follow the standing experiment.

Use the fixed, warmed-up GMA3150 route and repeat in order A–D–D–A
in one client session. At its start use `/profiler start client route_a`
or `/profiler start client route_d`. The corresponding mode appears
in game and the `SolidPackRoute` marker goes into the capture and log.
Use `/profiler stop client` at the endpoint, with the same route and
settings across runs. Both modes disable call-stack sampling and use
the same DX9 timing diagnostics. A uses the current dev path and D
uses the 512-vertex split and per-batch pack. Attach the four `.hzperf`
captures and the matching `latest.log`.

`solid_plan_reused_frames`, `solid_pack_frames`, and
`solid_pack_on_rebuild_frames` count actual coverage. Compare the
combined solid and plan times and the entire DX9 renderer, including
`d3d9_solid_pack_match`, worker cost, downstream draws and frame p95/p99.

#### Audited Win7 packages for the SolidPack route

Win7 dev x64 and x86 at `ab61aa3b217eb46d56c3cd04790b59fed01a7b22` passed the executable
and COM import audits, 15 import policy tests, and 36 CPU resource
and shader tests. [Run 46270158509](https://github.com/Mamsikas/horizon-legacy/actions/runs/46270158509)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46270158509/artifacts/15314652085) | `589b7df19fb4cb4cb10f97dcffc4359353ea0c0026fdd31ec3f330e232fb1401` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46270158509/artifacts/15314403148) | `5ad4f0712284da02318654e1cb3a2602c7e82d5032eb53bd93bd49a6cc8d312b` |

Local ordinary and dev checks and the cross-target renderer test
checks passed for both architectures. The 43 DX9 dev tests, the
host byte-order and unchanged-neighbor checks, and the route command
parser check passed. Route performance, visuals and device Reset
coverage need a native HAL run.

#### Per-batch pack route results on GMA3150

The A–D–D–A recordings at 14:48:55, 14:54:19, 15:00:53 and
15:06:02 UTC match `latest (6).log` and clean Win7 dev x64
`ab61aa3b217eb46d56c3cd04790b59fed01a7b22`. All runs use Chell
1.8b HAL, SWVP, 1024×600 and RGB565. The single route-mode mark
in each file agrees with the log. All four stops were normal,
with exact agreement between the native presented and captured
frame counts. The log reports zero aborted frames and failed COM
calls inside the route windows. The captures contain no forced reset.

| Run | Seconds / frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan, ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 | 302.257 / 4,938 | 16.337 | 60.61 / 91.64 / 103.42 | 108.53 | 44.87 / 26.83 |
| D1 | 308.134 / 5,281 | 17.139 | 57.59 / 89.92 / 100.86 | 108.29 | 42.95 / 25.49 |
| D2 | 299.101 / 4,882 | 16.322 | 60.86 / 91.41 / 104.97 | 115.16 | 44.76 / 26.63 |
| A2 | 299.251 / 4,796 | 16.027 | 61.85 / 92.26 / 105.29 | 113.76 | 45.63 / 27.29 |

Combined A versus D yields 16.183 → 16.736 FPS, 45.24 → 43.82
ms/frame DX9 and 27.06 → 26.04 ms/frame solid plus plan. At the
same elapsed five-second intervals within 0–295 s, D1 lowers DX9
in 36 of 59 windows versus A1, with a median saving of 1.19 ms.
D2 lowers DX9 in 35 of 59 versus A2, with a median saving of 0.38 ms.
The 90–150 s interval has higher solid-plus-plan and DX9 wall in
both D comparisons. The D2 slowest 1% mean is 1.41 ms higher than
in A2 despite the lower p95 and p99. Its 191.10 ms frame includes
56.22 ms solid and 16.44 ms terrain cache. A nearby 152.64 ms
frame includes 45.55 ms terrain cache. Elapsed windows approximate
route position. D1 sends 5.4% fewer dynamic entity vertices than A1,
and D2 and A1 have nearly equal combined solid wall on 30–295 s.
Scene variability contributes to the difference among the runs.

| Run | All-plan reuse | Frames with packed draws | Packed draws during plan rebuild | Saved draws per frame | Split vertices removed per frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 | 323 / 4,938 | 0 | 0 | 0 | 0 |
| D1 | 417 / 5,281 | 1,500 (28.4%) | 1,376 | 3.70 | 2,187 |
| D2 | 311 / 4,882 | 1,087 (22.3%) | 972 | 3.08 | 2,113 |
| A2 | 314 / 4,796 | 0 | 0 | 0 | 0 |

In D, 2,348 of 2,587 packed frames rebuild the whole plan. Per-batch
validation therefore works in motion. Across all D frames it saves
3.40 indexed draws on average and the split adds 2.46 draws while
skipping 2,152 vertices. The observed total is 130.81 → 129.24
indexed draws and 76,844 → 72,966 submitted vertices per frame
across A and D. Packing copies the submitted vertex bytes, so the
gap split and scene differences account for the vertex decrease.

D records 84 attempts, 83 worker jobs, 81 uploads, two stale
results and zero rejected allocations. Jobs decode 97.89 MiB total
and take 1.341 s of worker wall time, averaging 16.2 ms with a 43.69 ms
maximum. The VBs total 30.57 MiB of uploads. The render-thread match,
plan and upload spans total about 0.030 ms/frame within the recorded
planning time. Worker and render wall overlap. Median render-thread
CPU execution is about 94% of the sampled intervals. 307 of 311 EVENT
samples complete by the next render and four by the second render.
There are no GPU pass timestamps to divide SWVP, driver and raster time.

#### Isolate packing on the GMA route

The combined D result merits keeping the route candidate. Packing
works across plan changes, while the gain from packing alone needs
a comparison with the same gap policy. Keep A for ordinary dev
gameplay and use the existing standing and route modes to assess D.
`/profiler start client route_b` now selects the same 512-vertex
split as `route_d` and keeps draws in their original arenas. The
route markers, settings, capture options and timer behavior are
shared. `benchmark.rs` owns the additional route selector and the
test that B and D enable the same gap policy.

Use B–D–D–B on the same five-minute route in a single x64 session.
Start each recording after the same warmup and stop with
`/profiler stop client` at the same endpoint. Attach four `.hzperf`
files and the matching `latest.log`. Compare native vertices,
solid plus plan, total DX9, p95/p99 and slowest 1% across both
pairs. Verify B shows no pack activity and D reports `solid_pack_frames`.
Retain per-batch packing on motion only if the B/D data supports it.

#### Audited Win7 packages for the split-only control

Win7 dev x64 and x86 at `89e2fe6b09b15aa7d3678b439cf7ba9c8029a64c` passed the executable
and COM import audits, 15 import policy tests, and 36 CPU resource
and shader tests. [Run 46277708369](https://github.com/Mamsikas/horizon-legacy/actions/runs/46277708369)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46277708369/artifacts/15317741319) | `55c2c2b9afebf4de93166850092b13d5cd308dc865368a5377e019471f9b4911` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46277708369/artifacts/15318385086) | `ef0f840dceefb49c11532dd7cdf9f8d71156793d08197d569eb797daee0d920d` |

Local ordinary and dev checks passed for both Win7 targets, along
with 43 DX9 dev unit tests and the route command parser test. The
new selector's B/D timings and visual and Reset coverage on HAL
are pending the hardware comparison.

#### Isolated packing result on the GMA3150 route

The B–D–D–B captures beginning 15:46:37, 15:51:50, 15:56:57 and
16:03:49 UTC match `latest (7).log` and clean Win7 dev x64
`89e2fe6b09b15aa7d3678b439cf7ba9c8029a64c`. All use the GMA3150
Chell 1.8b HAL, SWVP, 1024×600 and RGB565. The four files contain
the expected mode marks, normal stops and exact native/capture
frame count agreement. There were zero aborted frames and failed
COM calls in the labelled windows.

| Run | Seconds / frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan, ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| B1 | 298.971 / 5,026 | 16.811 | 58.91 / 91.07 / 105.07 | 114.19 | 43.76 / 26.15 |
| D1 | 298.840 / 4,984 | 16.678 | 59.31 / 90.61 / 103.27 | 109.92 | 43.98 / 26.29 |
| D2 | 302.063 / 4,967 | 16.444 | 59.32 / 92.82 / 120.11 | 153.47 | 44.31 / 26.43 |
| B2 | 304.101 / 5,065 | 16.656 | 59.69 / 90.45 / 104.90 | 116.45 | 43.90 / 26.18 |

Combined B → D changes 16.733 → 16.560 FPS, 43.83 → 44.14 ms/frame
DX9 and 26.17 → 26.36 ms/frame solid plus plan. D is slower on
these means in both pairs. Across the common first 295 seconds,
the five-second paired median DX9 changes are +0.01 and +0.29 ms.
The mode is slightly slower even before the late D2 spike. On
0–280 s DX9 increases 43.27 → 43.52 and 43.25 → 43.36 ms/frame.
The elapsed windows give approximate route alignment.

D reuses packed geometry in 2,965 of 9,951 frames (29.8%). Of
those, 2,694 rebuild the whole plan. The pack accounts for 3.81
saved calls per frame while the observed indexed draw count falls
133.57 → 128.53 and `NumVertices` is close at 74,009 → 74,168.
The measured split skips 2,223 and 2,276 vertices in B and D.
D makes 80 worker jobs, 77 uploads and three stale returns, with
zero rejected allocations. It decodes 89.88 MiB cumulatively in
1.212 s of worker wall time, with a 51.36 ms maximum. Packed VB
uploads total 26.03 MiB. The render-thread match, plan and upload
spans total about 0.027 ms/frame within the combined solid time.

D1 improves p99 by 1.80 ms. D2 raises p99 by 15.21 ms, with 40
of its 50 slowest frames around 280–290 s. Over 280–295 s DX9,
solid, tick and world-update times all rise against B2. The log
also shows chunk arrivals and arena compaction in that interval.
The net queue and CPU effects of the isolated move cannot be
attributed to pack rebuilds alone. The result is a lack of a
repeatable motion gain even away from the major spike. There
are no hardware GPU timestamps.

#### Use the split in dev SWVP and retire moving packing

Restore the whole-plan packing code from `3a51a88682` for the
labelled standing suite. Remove the moving per-batch implementation
and its route selector. Raw measurements and the Win7 packages
above preserve the motion trial. The original standing result
supports retaining C/D there as benchmark arms.

Use the 512-vertex gap split provisionally as the ordinary dev
SWVP plan. B consistently lowers solid time in the earlier
standing comparison. The A/D and B/D motion tests support
continuing with the split as the candidate, with the direct moving
A/B comparison still pending. The code uses the original resident
VBs, quad ordering and culling, with the same 512-vertex threshold.
`benchmark.rs` owns the mode, `device.rs` applies it from software VP
caps, and the renderer still invalidates the plan when the effective
threshold changes. The dev feature owns the default.

On the warmed-up GMA3150 route use `/profiler start client route_a`
for the unsplit control and `/profiler start client route_b` for the
new dev plan. Stop and save at the same endpoint. The
`trial=SolidGapsRoute` marks identify the two modes. Use a direct A/B
pair first, check the terrain at the screen edges while turning, and
compare `solid_gap_vertices_removed`, total DX9 and frame p95/p99.
Native visual and Reset checks remain open.

#### Audited Win7 packages with the dev SWVP split enabled

Win7 dev x64 and x86 at `2debe2e5ffd8095d38ac96622c35f3014b434732` passed the PE executable
and COM import audits, 15 import policy tests, and 36 CPU resource
and shader tests. [Run 46283228904](https://github.com/Mamsikas/horizon-legacy/actions/runs/46283228904)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46283228904/artifacts/15320126067) | `60a1bca5ae381c68c643d466ca22b18982b583a213e219da7be3232cbac0dac9` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46283228904/artifacts/15319798537) | `887b8682853a1dbe9bf22793168d4b4991094bf349ca24cf8fac9a18f475c2fc` |

Local ordinary and dev compile checks, including compilation of
renderer tests, passed for both targets. All 43 DX9 dev unit tests and the
route command parser check pass.

#### Direct 512-vertex split comparison on the GMA3150 route

`A1.hzperf`, `B1.hzperf`, `B2.hzperf` and `A2.hzperf` match
`latest.log` and clean Win7 x64 `2debe2e5ffd8095d38ac96622c35f3014b434732`.
The original capture names end in `045138Z`, `045708Z`, `050234Z`
and `050836Z`. The route marks confirm A–B–B–A on the same
Chell 1.8b GMA3150 HAL, SWVP, 1024×600 and RGB565 session.
All stops are normal. The 19,545 captured frames match the native
presented counts exactly, with zero aborted frames or recorded COM
failures in the route windows.

| Run | Seconds / frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan, ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 | 302.842 / 4,777 | 15.774 | 60.92 / 98.38 / 137.81 | 192.94 | 46.42 / 27.90 |
| B1 | 299.873 / 4,926 | 16.427 | 60.18 / 92.67 / 111.97 | 127.19 | 44.70 / 26.95 |
| B2 | 298.897 / 4,914 | 16.440 | 59.89 / 92.86 / 113.15 | 128.62 | 44.64 / 26.84 |
| A2 | 301.139 / 4,928 | 16.365 | 59.74 / 93.55 / 112.90 | 124.11 | 44.95 / 27.12 |

Combined A → B gives 16.068 → 16.434 FPS, 45.67 → 44.67 ms/frame
DX9 and 27.50 → 26.90 ms/frame solid plus plan. B skips 2,275
vertices and adds 2.56 indexed draws per frame in its own counters.
Observed indexed draws are 131.65 → 134.14, and `NumVertices` is
75,685 → 74,152 across A and B. The scene and visible geometry
vary slightly by run. Both arms draw from the resident arenas and
record zero pack jobs or packed draw activity.

In complete five-second windows on 0–295 s, B cuts solid plus plan
in 38 of 59 and 33 of 59 paired windows, with median savings of
0.70 and 0.17 ms. Median DX9 savings are 1.32 and 0.20 ms. Matching
elapsed time approximates route position. In the second pair, B's
0–30 s interval is 2.18 ms slower in DX9. Over 30–295 s B is 0.39 ms
faster in DX9 and 0.33 ms faster in solid plus plan.

Several A1 slow frames contain 80–115 ms in dynamic entity submit.
That transient workload contributes to the large A1/B1 FPS and p99
difference. The second pair has a smaller FPS gain of 0.076 and a
0.25 ms p99 increase, with slowest 1% mean 4.51 ms higher. p95
improves in both pairs. All 305 measured EVENT results complete by
the next render, with no GPU timestamp data. The capture has no
record of a Reset or of an explicit visual check after the route.

Keep the 512-vertex split as the dev SWVP default based on the
direct moving A/B and the earlier standing result. Preserve
`route_a` as the unsplit reference. Native visual and Reset coverage
remain open. Solid plus plan still accounts for about 26.9 of the
44.7 ms/frame of DX9 on the B route. The benchmark and policy are
already in the audited package above.

#### Route C experiment for interior solid gaps

The starting revision is `6801c1f797a0ed733a1ebe57bfcbd1c88222ec5e`.
Route B submits about 74,152 solid `NumVertices` and 134.14 indexed
draws per frame on GMA3150. Its cluster window keeps every quad
between the first and last potentially visible clusters of a packet.
The measurements above do not show how much of that interior work is
outside the frustum.

`/profiler start client route_c` checks the interior of that same
window for consecutive clusters that are fully outside the padded
frustum. A cut needs at least 512 vertices. Unknown bounds and
clusters touching the padded frustum remain eligible for drawing.
The cut mask enters the exact plan stamp. Section revisions, arena
changes, device Reset and benchmark changes still invalidate the plan.
Each retained quad stays in the original VB and arena order with the
same material, texture, depth and fog. The existing bound of 128
cluster boxes per section still applies. The experiment adds at most
three partitions to a packet slice and allocates no new GPU resources.

Use `route_b` for the control and `route_c` for the candidate in one
Win7 dev SWVP client. This C arm is independent of the stationary
SolidPack suite. Outside the route capture the dev client uses B.
Record the same warmed-up route for each, stop the capture at the
same endpoint and attach the two captures and matching `latest.log`.
Compare solid plus plan time, DX9 frame wall, frame p95/p99,
`dip_num_vertices` and `dip_ranges`. `solid_inner_gap_vertices`
counts eligible interior vertices before mapping arena slices.
The submitted ranges show how many were actually saved. More splits
increase driver calls, and additional frustum checks cost CPU time.
Check terrain at the screen edges while turning and through a resize.
The FPS and visual result require the native GMA3150 comparison.

#### Audited Win7 packages for route C and the TNT flash

Build `a527da31ee85493b331d6a235552d9ec181e9ebf` includes the route C experiment
and the DX9 TNT flash. `benchmark.rs` adds the route arm. `device.rs`
gates it on software VP and `submit_profile.rs` logs its vertex count.
`legacy.rs` invalidates the plan when the arm changes. `solid_cache.rs`
tests and records the interior ranges. `frame.rs` submits the plan and
maps entity overlay 5 to the existing white OverlayTexture texel.
Primed TNT and TNT minecarts reuse the existing overlay shader and
capability-dependent fixed-function fallback. The client test steps
are in `packaging/win7-client/TESTING.txt`.
[Route C commit](https://github.com/Mamsikas/horizon-legacy/commit/438dd89acf382b03a67eb7e1553bb436c99e7cfb)
[TNT flash commit](https://github.com/Mamsikas/horizon-legacy/commit/a527da31ee85493b331d6a235552d9ec181e9ebf)

Both Win7 dev Thin LTO packages passed the executable and COM import
audits, the 15 import policy tests, and the CPU resource and SM2 shader
tests. Ordinary and dev cross-checks, including compilation of renderer
tests, passed on x64 and x86. The host passed 44 DX9 dev tests, route
command parsing, the overlay texel tests, and the solid plan checks
across different arena slice boundaries.
[Run 46362025069](https://github.com/Mamsikas/horizon-legacy/actions/runs/46362025069)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46362025069/artifacts/15351523191) | `602aa220b53b23528caf27e64f40328c0e32f8de9d79a9336ac91d1a8df04386` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46362025069/artifacts/15352345183) | `a7e8f9c223fd8cd8a489113e211f669b9101b1b0a7fc0af6977960e065600438` |

GMA3150 frame timing, turning and resize, and the TNT flash still need
native checks. Start with one B run and one C run to measure the size
of the saved vertex work before spending time on more repetitions.

#### Interior-gap result on the GMA3150 route

The two-chunk captures `profile-20261130-130024Z.hzperf` and
`profile-20261130-130545Z.hzperf` are B and C on Win7 x64
`a527da31ee85493b331d6a235552d9ec181e9ebf`. The matching log accounts
for all 10,069 presented frames, with zero aborted frames and COM
failures. Both captures report 72–81 chunks. The earlier four-chunk
capture is a different workload.

| Arm | Seconds / frames | FPS | Frame p50 / p95 / p99, ms | Slowest 1% mean, ms | DX9 / solid plus plan, ms/frame | Solid DIP / NumVertices per frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| B | 300.727 / 5035 | 16.74 | 59.12 / 91.68 / 103.56 | 110.66 | 43.78 / 26.11 | 134.18 / 74,031 |
| C | 302.657 / 5034 | 16.63 | 59.16 / 90.76 / 103.72 | 110.62 | 43.87 / 26.23 | 132.73 / 73,792 |

C found 167 eligible interior vertices per frame, about 0.23% of
B's solid volume. Relative to B it saved about 141 more vertices
in gap splits and raised plan time from 0.49 to 0.55 ms/frame.
Actual DIP counts also reflect camera and scene differences.
Solid plus plan was 0.035 ms slower at the median of 59 paired
five-second windows. All 157 logged GPU EVENT results completed by
the next render. This is enough to reject the strategy for its small
coverage. The pair does not establish a hardware regression of
0.11 FPS. Keep B, retire route C and its counter, and retain the
audited experimental packages for reference.

In B, the 79 sampled solid intervals total 2,050 ms wall and
1,997 ms of render-thread CPU. That supports prioritizing software
vertex processing and submission on this route. The EVENT queries
give completion bounds. GPU elapsed time and VRAM usage are unknown.

After the single-client smoke test, check whether tighter bounds on
smaller runs of consecutive solid quads during DX9 mesh conversion
can remove appreciably more SWVP work. Horizon's meshlets provide a
reference for computing conservative sub-section bounds within the
existing facing and material groups. First compare submitted
`NumVertices`, draws after arena coalescing and additional plan work
against B. Preserve vertex and draw order within each packet and use
the existing per-section bounds budget. If the counts warrant a
native comparison, use the warmed heavy standing scene first and
then compare the promising arm against B on the two-chunk route.
[Horizon meshlet partitioning](../crates/horizon-client-render/src/mesher/meshlet.rs)

#### Audited Win7 package with both renderers

Build `18e465ff72e2ce534b2af6642aacc1556ba68b1f` packages one
`horizon-client.exe` from `horizon-game`. Auto uses Horizon's hardware
backend search and falls back to the DX9 HAL. The DX9 tab and particle
column filter follow the active renderer. The filter shares the loaded
column rule used for block entities and attached models.
[Backend selection](https://github.com/Mamsikas/horizon-legacy/commit/b5f0d4aff4c34d881ce562206db3b19983cdbdcf)

The PE audits passed for x86 and x64, including the COM probe and
the executable's static and delay import tables. The combined audit
checks the exact Win7 WGL, DXGI 1.1 and SetupAPI imports. Vulkan,
DX12 and the shader compilers remain optional loads. The 17 import
policy tests and the CPU resource and SM2 fog tests passed in Actions.
Local cross-checks passed for ordinary and dev Win7 x86 and x64,
including compilation of renderer tests. The upstream wgpu build
without legacy support passed the Linux compile check.
[Import policy](https://github.com/Mamsikas/horizon-legacy/commit/18e465ff72e2ce534b2af6642aacc1556ba68b1f)
[Build run](https://github.com/Mamsikas/horizon-legacy/actions/runs/46439565507)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46439565507/artifacts/15391515643) | `88e3ebd3b8c76ebbcf048a6e3ac6b20f7e86038e028b9169c73ee4f0b7ba56ac` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46439565507/artifacts/15391606172) | `030b16532ec0cce1a8ac011088c995882e3fbf45e2acf5f8a02877be5a8f5305` |

Native checks remain open. On the GMA3150, check the DX9 software VP
fallback, the Direct3D 9 tab, and block-break particles at the
two-chunk view boundary. On TeraScale 2 with Win7, select OpenGL,
restart, and check the backend in F3 and the ordinary Graphics pages.
The driver's WGL context and resources determine whether it can open
the wgpu device. Keep `latest.log` from each startup.

#### Athlon II M320 startup and the finer solid cluster trial

On GMA3150 the owner confirmed startup and that block particles stay
inside the loaded view. The confirmation did not include paired FPS
measurements. On Win7 x64 with Athlon II M320 and TeraScale, the same
package reported `0xc000001d` in `horizon-client.exe` at RVA
`0x54f566a`. Its log ended at `Horizon 0.1.0`, before adapter
selection was reported. The old x64 target enabled global SSSE3.
Athlon II Family 10h supports SSE3 and SSE4a.
[AMD processor data sheet](https://manuals.plus/m/62331680fdce097332364daf20150de4d88b5e2630f1b7ff7b52ddacf24e7931)

Both Win7 packages now target SSE3. DX9 selects an SSSE3 byte shuffle
for RGBA to BGRA texture rows of at least four pixels only after a
runtime CPU feature check. It uses the scalar channel order otherwise
and for the tail. Row pitch and alpha are preserved. Dev startup logs
the build SHA and detected SSE3/SSSE3. Graphics API offers Direct3D 9
as a saved restart choice. Auto still uses the normal backend search.

The dev SWVP trial `route_fine` adds smaller adjacent quad bounds
during DX9 atlas conversion. The existing coarse bounds are built
first. Both sets share the 128-box per-section limit (3 KiB of boxes).
A packet gets fine bounds when all its finer groups fit in the
remaining budget. The trial trims the ends of the original range
using only overlapping finer bounds. It retains the original
vertex order, material, arena, fog and 512-vertex gap rule. Invalid
bounds are conservative and the plan stamp tracks exact ranges.
Transitions invalidate the solid plan. Both arms build the same
metadata, so this measures submission after warmup.

On GMA3150, use the heavy server standing scene. Warm it up, then
run `route_b`, `route_fine`, `route_fine`, `route_b` with
`/profiler start client <mode>` for 90 seconds each, with
`/profiler stop client` after each. The candidate logs
`trial=SolidFineClustersRoute arm=C`. Compare `dip_num_vertices`,
`dip_ranges`, solid plus plan time, p95 and p99. Check the edges
while turning. Repeat on the fixed two-chunk route if standing shows
an appreciable saving in submitted work without higher frame time.

Build `a13af4956281015ba0bd43d77f6863fbb2a9f4f5` passed the x64
and x86 Win7 Thin LTO builds, executable and COM import audits,
17 import policy tests, and DX9 resource and SM2 tests in Actions.
The local DX9 dev suite passed 44 tests, including exact row swizzles
with unaligned buffers and partial SIMD groups. The three solid
clipping tests and route command parsing passed in host harnesses.
The portable texture module emits `pshufb` inside the CPUID-selected
function. The old fault RVA has yet to be matched against the
original executable. Native Athlon II startup and the GMA3150
`route_fine` comparison are pending.
[Changes](https://github.com/Mamsikas/horizon-legacy/compare/6ac1e74a74...a13af49562)
[Build run](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987)

| Package | Actions artifact SHA-256 |
| --- | --- |
| [x64](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987/artifacts/15484513013) | `49ebf3654a205ac1fcfebd7fbe9483bb67fdeaa05994062e680593bb9c25fb8a` |
| [x86](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987/artifacts/15485717331) | `d8dbb87f9d0e1bf31a57ae84a7e03859a83016caa630f39ec8589cc4a8f9811b` |

### Fine solid bounds on the GMA3150

All four captures are from the same Win7 x64 dev build
`a13af4956281015ba0bd43d77f6863fbb2a9f4f5`. The matching log shows Chell 1.8b
HAL, software VP, 1024×600 RGB565 and 81 resident columns. The configured
render distance was two chunks. B uses baseline solid clusters with gap
splitting. Fine also tests smaller bounds before coalescing the draw ranges.

| Capture | Seconds | Frames | FPS | Frame p50/p95/p99 ms | Slowest 1% mean ms | DX9 ms | Solid + plan ms | Entities ms | Solid DIP / NumVertices per frame |
| --- | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: | --- |
| b.hzperf | 90.093 | 1416 | 15.72 | 62.65 / 68.73 / 71.91 | 82.70 | 45.28 | 21.52 | 15.76 | 134.35 / 67742 |
| fine.hzperf | 89.999 | 1472 | 16.36 | 60.12 / 66.20 / 69.00 | 75.09 | 44.41 | 21.01 | 15.41 | 121.59 / 67436 |
| fine2.hzperf | 90.247 | 1429 | 15.83 | 62.19 / 68.01 / 70.35 | 73.69 | 44.96 | 21.28 | 15.69 | 129.00 / 67436 |
| b2.hzperf | 90.865 | 1443 | 15.88 | 62.11 / 68.18 / 70.55 | 75.00 | 45.34 | 21.37 | 15.79 | 130.95 / 68060 |

Fine rejected 2,600 additional candidate vertices in the sampled frames.
Coalescing reduced the net submitted difference to 306 and 624 vertices per
frame. Solid with plan construction used 0.51 and 0.09 ms less in the adjacent
pairs. The full-frame differences included shared prepare variation. This is
a repeatable directional signal in solid and needs a matched timing run before
adopting Fine. The GMA exposes an EVENT query in these logs. The elapsed spans
include driver waits and give no GPU timestamps.

The dev SWVP command `/profiler start client` runs 600 seconds, then saves and
restores the baseline. It alternates B and Fine (arm C) across four 150-second
blocks with B–C–C–B and C–B–B–C order. Two seconds of each slot are warmup,
leaving 284 nominal seconds per arm. Use the `trial=SolidFineClusters` and
`measuring=true` markers. The manual route commands and the old four-arm
`/profiler start client solid_pack` experiment are also available.

### Rolled-back upstream sync and cold mesh comparison

Synced `rdbtCVS/horizon` at `8c402229c92778294e2a729623355f8427372a3c`,
789 commits after `10b9f3472770ed9307e3d92a509d753f94a03a42`. The heap in
`streaming.rs` from `cbac118119` replaces the full pending-upload sort. The
DX9 submit adapter still lets edits to resident or staging sections pass
arrivals and transfers bulk input ownership to a bounded worker. Direct
player edits still take the immediate path. The upstream mesh job scheduling,
block-entity traversal, and frame/model resolution changes also apply to DX9
before it receives the shared geometry. GPU meshlets and Hi-Z remain specific
to the modern renderer. Preserved the fork's Win7 workflows, launcher tree,
README and roadmap.

The GMA captures above have about 0.01 ms/frame in `d3d9_arrival_uploads`.
They characterize warmed submissions. The full log also covers entering the
world. Its first two windows with completed conversions reported 7.34 and
3.32 ms average conversion wall time per section. Queue wall time averaged
114 and 81 ms, with peaks of 568 and 1,136 ms. In the second window 18 frames
submitted about 37,517 solid vertices per frame and spent 188.6 ms/frame in
the solid pass. The warm B arms submitted 67,742 to 68,060 vertices per frame
at 21.4 to 21.5 ms in that pass. Render-thread execution was about 22% of the
cold window. This makes submit waits and scheduling during arrival worth
measuring alongside conversion. The wall times do not isolate GPU execution.

Compared with the wgpu arena upload, DX9 also maps the atlas pages, converts
vertices, retains compressed CPU shadows and uploads native buffers. The
16-chunk Athlon observation needs its own cold capture. For a matched GMA check use the same saved
color, render distance, position and camera angle on `a13af4956` and the synced
client. Keep both on `route_b`. Measure the warm interval before F3+A, then
mark the remesh and measure the backlog and time until the view settles. FPS,
frame percentiles, `pr_entities`, entity convert/submit and local upload spans
have distinct interpretations. Compare both files and their logs.

#### Win7 build validation

Package source is `8d3248bb06252aecb1106eb7b1b199fbaacef38a`.
The Win7 script uses one client, the pinned November 11 nightly with
`build-std`, ThinLTO and the SSE3 baseline. The x86 archive passed its
static PE 6.1 import audit in Actions. The archive includes per-file hashes,
build settings and the JSON import report.

| Target | GitHub Actions artifact | Archive SHA-256 |
| --- | --- | --- |
| Win7 x86 | [15515965405](https://github.com/Mamsikas/horizon-legacy/actions/runs/46694342947/artifacts/15515965405) | `f5227637f2c457de67ddedf333bc615f693f38f8cc7235509a9540b997eba2df` |

The static import audit still rejects unknown and post-Win7 APIs. The new
Horizon power probe adds one verified Kernel32 export, `GetSystemPowerStatus`,
which Microsoft documents from Windows XP. Local checks also passed for the
Win7 x64 and x86 targets and the ordinary wgpu client. Host tests passed for
DX9 kernels and benchmark timing (47), the mesh upload queue (6), graphics UI
(36, one daily test skipped) and PE verification (17). The 24 menu shader
variants disassembled and translated with vkd3d. Native HAL startup, blur,
resize and performance still need a device test with this source.

The [x64 Actions job](https://github.com/Mamsikas/horizon-legacy/actions/runs/46694342947)
was stopped during the final build on repeat attempts. The local compiler hit
the 8 GiB environment limit. Restricting compiler concurrency, freeing allocator
pages sooner and reducing the final ThinLTO workload still produced an OOM kill.
That run published only the audited x86 package.

For a matched sync comparison with available packages, use
[the previous x86 archive](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987/artifacts/15485717331)
and the Win7 x86 archive above. Keep their architecture and game settings the
same. The existing `b` and `fine` captures used x64 and are reported separately.

#### Hosted Win7 package rebuild

Source `b3122ee4e79dc25028ad3c05e0547cef5cb2d62d` keeps the client code from
`8d3248bb06` and updates the build host setup and packaged test instructions.
GitHub-hosted x64 builds default to one Cargo job and can enable up to 16 GiB
of temporary runner-local swap. The pinned compiler, SSE3 and ThinLTO flags
stay the same. The preparatory Actions run confirmed that the host enabled
16 GiB of extra swap before it was cancelled for the newer commit.

| Target | GitHub Actions artifact | Archive SHA-256 |
| --- | --- | --- |
| Win7 x86 | [15592931782](https://github.com/Mamsikas/horizon-legacy/actions/runs/46855430621/artifacts/15592931782) | `95c4f9eb3f74c61cb6baee69d81d07999a66880d4ee783fc5339c672f80014d4` |

The x86 build and import audit took 24m15s. All 17 import policy tests and 39
DX9 library tests passed. The first [x64 job](https://github.com/Mamsikas/horizon-legacy/actions/runs/46855430621/job/143370853667)
lost communication with GitHub after 76m04s and published neither a job log
nor a package. The server annotation leaves the cause undetermined. Only
x64 was retried at the same source and flags. The existing
[Win7 x64 control](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987/artifacts/15484513013)
from `a13af4956` remains available.

The two pre-swap x64 runs after the sync reached `Compiling horizon-game`
roughly 11 minutes into their build steps. The successful x64 control reached
it at the same point. Both failures ended with runner shutdown and exit 143
about seven minutes later. The Win7 build script, hosted image version, pinned
toolchain and compiler flags matched the control. This locates the failures
late in compilation and leaves the operating-system cause unproven.

On hosted x64, the next build samples host RAM, swap traffic and the largest
Rust compiler process every 30 seconds. It reports key compiler processes
and the first low-memory sample as Actions annotations. The final executable's
rustc invocation also prints its pass timings. Where systemd scopes are
available, the Cargo build runs as the normal runner user with a compiler RAM
cap that leaves 2 GiB of the host outside the scope. This preserves compiler
flags and lets the compiler fail separately if its memory limit is reached.
Verified the sampler's exit-status handling and the scripted package paths for
local x64, hosted x64 with and without the scope, and hosted x86 with mock tools.

The [instrumented x64 run](https://github.com/Mamsikas/horizon-legacy/actions/runs/46870677122/job/143423846604)
at `bffff618407c4b439364bc2dc38fc85cc469d20b` activated the compiler scope
and saved its log. The final `horizon_client/bin` Rust compiler rose from
1.5 GiB RSS to 13.4 GiB. In two minutes, host free swap fell from 19,455 MiB to
3,241 MiB. The run ended at exit 143 before completing the executable. This
establishes late x64 compiler memory pressure. The last samples leave the
exact LLVM pass and the process that sent SIGTERM unresolved.

The next x64 test keeps `opt-level=3`, ThinLTO and SSE3. The package script
sets four codegen units for `horizon-client` and `horizon-client-render`.
The base profile still uses one elsewhere. The script records the overrides
in `build-info.txt`. The `source=before-sync` workflow dispatch runs the same script
on `a13af4956` to produce a matching x64 control. The older x64 archive used
one unit per package and remains a separate reference.

The first [split candidate](https://github.com/Mamsikas/horizon-legacy/actions/runs/46877424514/job/143447179256)
at `7841034566d0277330c3aefea8563eabca79ef1d` again ended at exit 143 in the
final Rust compiler. Its last sample had 13,711 MiB of compiler RSS and
2,165 MiB of free swap out of 19,455 MiB. Retain the same codegen settings for
the comparison. Raise the temporary hosted x64 swap ceiling to 32 GiB when
the runner has space, and record ThinLTO module starts to localize the spike.

The matched x64 control `a13af4956281015ba0bd43d77f6863fbb2a9f4f5` built
successfully using the same codegen settings in
[run 46877499356](https://github.com/Mamsikas/horizon-legacy/actions/runs/46877499356).
Cargo used 32m28.57s. The final compiler measured at most 1,964 MiB RSS in
23 samples and the host recorded no swap traffic. ThinLTO took 662.58s and the
native linker took 0.789s. The pre-sync control therefore stays well below the
post-sync candidate's memory pressure on the same toolchain and profile.
The package passed the Win7 import audit, 17 audit-policy tests and 37 DX9 tests.

| Target | GitHub Actions artifact | Archive SHA-256 |
| --- | --- | --- |
| Win7 x64 control | [15602413875](https://github.com/Mamsikas/horizon-legacy/actions/runs/46877499356/artifacts/15602413875) | `f79d793278685feaa3626fbf4f11b84de5753c219b8e1ae1ce2df3adf8306767` |

The [32 GiB swap run](https://github.com/Mamsikas/horizon-legacy/actions/runs/46882878567/job/143466282732)
at `545ce72469ab7ee3a93d05c5e47d558dea7dace7` reached LLVM's actual error.
With 15,657 MiB of free host swap in the last sample, the final compiler
aborted after `running thin lto passes over horizon_client_lib...-cgu.0`.
LLVM reported `SmallVector unable to grow` at requested capacity 4,294,967,296.
The linker never ran. The next x64 package gives only `horizon-client-lib`
eight codegen units and uses the base setting for the other libraries.
The matching control must be rebuilt under that same per-package override.

With that override, [run 46890033775](https://github.com/Mamsikas/horizon-legacy/actions/runs/46890033775/job/143491318283)
encountered the identical LLVM error while processing the unsplit
`horizon_client_render` module, after finishing the `horizon_client` module.
Test the two affected crates together: eight units for `horizon-client-lib`
and four for `horizon-client-render`. The compiler probe can capture one
short stack trace on memory pressure when GDB is available.

The combined [candidate](https://github.com/Mamsikas/horizon-legacy/actions/runs/46896960939/job/143515858656)
at `5ffadfa120ccac65b2947a28bd05c28d81743281` failed with the same LLVM error
on the remaining single `horizon_client` module. The last sample still showed
18,427 MiB of free swap. GDB was absent on the runner. The corresponding
[control](https://github.com/Mamsikas/horizon-legacy/actions/runs/46897055114/artifacts/15616202520)
passed the Win7 audit and used no swap. The next trial applies four units to
`horizon-client` as well and installs GDB for the one-shot x64 compiler stack.

To isolate the sync, `source=sync-checkpoint` starts from merge
`d61ff382159c47911429e0b57eff18539a8167b0`. It applies the missing DX9 shader-pack
interface methods from `0e5119f723` and the audited import policy from
`8d3248bb06`. This source predates the later menu blur, color default and
benchmark changes. It uses the original one-unit `legacy` profile and the
same pinned LLVM with the memory and stack probes. Record its result as a
compiler diagnostic.

[Run 46912434018](https://github.com/Mamsikas/horizon-legacy/actions/runs/46912434018/job/143571207560)
reproduced the `SmallVector` limit failure and the `ScheduleDAGRRList` stack
on this checkpoint. Its final compiler hit the error while emitting the
`horizon_client_render` module. This places the trigger at the merge plus
the required compatibility fixes. The later menu blur, color default and
benchmark commits are outside this source. The precise input change within
the merge was not isolated.

The [all-three split candidate](https://github.com/Mamsikas/horizon-legacy/actions/runs/46910890187/job/143565677856)
at `c569559e4e6e326b79e3a722c97ca1d6d57b48b3` still hit the LLVM size limit.
The GDB sample shows `ScheduleDAGRRList::Schedule` growing a `SmallVector`
through `SelectionDAGISel::CodeGenAndEmitDAG` during x64 ThinLTO code emission.
Another Win64 program reports the same scheduler and error in LLVM 23 and 24.
[LLVM issue 233209](https://github.com/llvm/llvm-project/issues/233209)

Restore one codegen unit per package. The targeted Win7 x64 workaround uses
`-pre-RA-sched=linearize -enable-misched` on the final rustc invocation.
It bypasses the SelectionDAG scheduler that failed and schedules the emitted
instructions with MachineScheduler. ThinLTO, SSE3 and `opt-level=3` remain in
the profile. Win7 x86 uses its original scheduler. Use the same x64 scheduler
for both gameplay comparison packages. The alternative `fast` SelectionDAG
scheduler crashed during a small local x64 ThinLTO compile and was discarded.
The chosen scheduler built a small `x86_64-win7-windows-gnu` program locally
with the pinned toolchain and `build-std`. That PE 6.1 passed the static import
audit.

#### Failed GMA startup after the MachineScheduler rebuild

The synced candidate `5f4877585268cbe15d1cb4015aa83e5b293cbb4d` completed with
the targeted scheduler. Its game build took 30m23.54s, with 600.084s in
ThinLTO and 0.587s in the native linker. The final compiler peaked at
2,643 MiB RSS across 21 samples and host swap traffic was zero. The build
and Win7 audit succeeded, with 17 import-policy tests and 39 DX9 tests.
The client Rust source matches `8d3248bb06`.

The matching pre-sync control uses the same final rustc arguments. Its game
build took 35m12.19s and the final compiler peaked at 2,538 MiB across 25
samples. It recorded zero swap traffic. The Win7 audit, 17 import-policy tests
and 37 DX9 tests passed. On native Win7 with N455/GMA3150, both archives
immediately exited with `0xc0000005` before producing a game log. They are
excluded from performance comparisons.

| Package | Source revision | GitHub Actions artifact | Archive SHA-256 |
| --- | --- | --- | --- |
| A, pre-sync x64 | `a13af4956281015ba0bd43d77f6863fbb2a9f4f5` | [15629927987](https://github.com/Mamsikas/horizon-legacy/actions/runs/46918910066/artifacts/15629927987) | `a3cf98afd13b6ae79e19e707ffdd2b9194c20b46fb32933aea62fddb54a13bc6` |
| B, synced x64 | `5f4877585268cbe15d1cb4015aa83e5b293cbb4d` | [15630546675](https://github.com/Mamsikas/horizon-legacy/actions/runs/46918826991/artifacts/15630546675) | `f786d5d0abdac729fe0fa498eb7e3bd46b39a486a96af7821dc1cc0a0eef8f22` |

The source of A also produced the previously working [original x64
archive](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987/artifacts/15484513013)
with the default LLVM scheduler. The common x64 codegen override is the
leading suspect. The faulting instruction was not captured. Also, the
compiler stack identifies the failing LLVM pass, while the triggering source
change within the full sync remains unknown. A package and PE import audit
cannot establish startup on the native driver.

Restore the pre-sync source at `acfd044fca39a4a70f268a58f8e397a19c171cba`
and its original toolchain configuration. The development workflow still
builds x64 automatically and allows manual x86 builds. Preserve the
historical results above. Assess selective ports from upstream against this
base, after confirming native startup.

### Fine standing comparison for 0.1

Three native 600-second runs used the recovered x64 dev build
`6abb1c7bceb16f2e7e69abc92a4b89bf37fe6db5` on Atom N455 with GMA3150,
Chell 1.8b, HAL software VP and 1024×600 RGB565. The captures contain every
frame's wall time. Compute frame percentiles inside the measured slots and
use complete five-second blocks for the phase means. The log closes the
submission window before changing its arm label.

| Capture UTC | B → Fine FPS | Solid + plan B → Fine, ms/frame | Frame p95 B → Fine, ms | Frame p99 B → Fine, ms | Slowest 1% mean B → Fine, ms | Solid NumVertices B → Fine |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 17:30:37 | 16.31 → 16.35 | 21.05 → 21.06 | 66.27 → 65.67 | 69.10 → 69.81 | 72.25 → 88.46 | 67,557 → 66,520 |
| 17:41:25 | 16.11 → 16.42 | 21.31 → 21.14 | 67.27 → 65.37 | 95.18 → 70.78 | 102.84 → 89.97 | 68,143 → 66,999 |
| 17:58:23 | 16.11 → 16.28 | 21.35 → 21.19 | 67.20 → 66.24 | 95.60 → 90.07 | 104.47 → 99.88 | 68,181 → 67,411 |

Fine submits fewer vertices in each run. Draw count is about level, and
index-plan time rises by about 0.075 ms per frame. Out of 24 adjacent B/Fine
pairs, 15 favor Fine for solid plus plan and 19 favor it for mean frame time.
Median paired solid plus plan savings are 0.08 ms. The first capture's tail
contains a burst around 390–397 seconds, with both solid and other frame work
visible in the slow events. These captures do not isolate its cause.

The initial distribution candidate `8a8c25356c` used B. The 0.1 candidate
uses Fine on software VP after review of the three standing repeats.
Mean FPS over the measured slots was 16.18 → 16.35, with p95 improving
in each repeat. Fine uses the shared cap of 128 coarse and fine boxes per
section and retains the 512-vertex split at culled gaps. The distribution
build also uses the measured SWVP entity upload and binding paths and
the exact atlas UV and FFP shadow encoders. The benchmark, GPU query
diagnostics and periodic DX9 statistics are dev features. Native startup
was verified on the recovered dev build. The distribution candidate's
startup, visual checks and movement performance require a native run.
These captures quantify steady rendering. They contain little mesh arrival
work for evaluating the port of upstream `96d758bf25`.

### DX9 entity rendering for 0.2

Control client `819189ca67` compared the 0.1 renderer (`e976bb861b`) with
the selected entity changes in one executable. These measurements precede
the removal of the control code and the F3 split. Standing used four pairs
of 75-second samples with three seconds of warmup per sample. The walk
used one manually driven pair per machine, about 150 seconds per variant.

| CPU / GPU | VP | Warehouse FPS | Walk FPS | Warehouse dynamic conversion (ms/frame) |
| --- | --- | ---: | ---: | ---: |
| N455 / GMA3150 | SWVP | 15.986 → 17.651 (+10.42%) | 16.171 → 16.896 (+4.48%) | 5.614 → 1.843 |
| 640M / GeForce 310M | HWVP | 83.908 → 84.092 (+0.22%) | 84.009 → 87.358 (+3.99%) | 1.855 → 1.505 |
| M320 / Mobility Radeon 4570 | HWVP | 67.476 → 70.491 (+4.47%) | 61.195 → 64.909 (+6.07%) | 2.668 → 1.344 |

All four warehouse pairs favored the new path on the GMA and Radeon.
Excluding the Radeon pair with camera movement gives +4.61%. The GeForce
warehouse result and the GMA solid-only control (44.932 → 45.094 FPS)
were within the variation between pairs. Mean time for the slowest 0.1%
of warehouse frames increased on all three machines. The slowest 1% of
walk frames improved on all three, though route and server load can vary.

Both VP modes reuse face attributes, UV mappings and batch storage.
SWVP additionally submits eligible dynamic quads from user memory with a
buffered fallback. HWVP keeps its vertex buffer path. F3 breaks down the
previous DX9 entities CPU time by source, including cached sections under
block entities. In mixed frames, setup and submission of shared batches
appear once on a separate line. Late effects and hand rendering retain
their existing timing scope.

### DX9 shelf contents

Shelves, vaults, campfires and brushable blocks append item geometry
between dropped items and ominous item spawners. F3 attributes the first
four to block entities without moving any draws. F3 measures DX9 pass CPU
time. The nested profile span `eg_shelves` measures preparation inside
`eg_items_misc`. Adding the child to its parent would count that work twice.

Shelf contents use the same loaded columns as DX9 block models and keep
the existing 64-block limit. Only quad models with known bounds can fail
the camera test. Special models still render normally. This does not test
occlusion by walls. Both VP modes use the same CPU path.

A plain, unmodified stack with one unconditional, untinted model can reuse
its local bounds and a vertex template per facing. The cache holds up to
1024 item IDs and 4 MiB of vertices. A different item renderer, atlas
revision or dimension lighting mode invalidates the entries. Visibility,
placement, view translation and light stay live, including emission.

### Shelf and moving-camera decisions for 0.2

Client `c4fe922d52` on the GMA3150 recorded six complete captures. Each
used four windows, each with 0.5 s of warmup and at least 7 s of measurement.
The two shelf comparisons kept EE9 enabled in both arms. These are
within-build comparisons, separate from the earlier 0.1 controls.

| Scene | Order | FPS | Shelf preparation (ms/frame) | Shelf vertices/frame |
| --- | --- | ---: | ---: | ---: |
| Roof, looking straight up | ABBA | 12.182 → 73.375 | 28.010 → 2.221 | 64,832 → 864 |
| Shopping centre, run 1 | BCCB | 7.376 → 8.309 | 20.156 → 6.222 | 43,952 → 43,952 |
| Shopping centre, run 2 | CBBC | 6.799 → 7.584 | 20.010 → 6.204 | 43,952 → 43,952 |

A drew shelf contents within the original distance. B added column and
frustum tests. On the roof, the frustum rejected 243 of 252 items per
frame, including 231 before model resolution. C also reused template
vertices. Inside, 60 items were outside active columns and 30 more missed
the frustum. C reused 141 of the 162 remaining items (36,104 vertices)
and resolved 21 live. Pooled preparation fell from 20.086 to 6.213 ms
per frame. Both checks and the template cache stay enabled.

The shopping-centre captures still averaged 46.2–46.4 ms per frame for
the DX9 `entities` pass and 32.5–35.1 ms for `terrain solid`. The first
includes both entity types. Its conversion and submission spans include
the shelf draws along with other models. These captures cannot isolate
the GPU time of shelf draws. The two runs also differed in GUI and HUD
work, so compare variants within each run.

EE9 copied groups of eight converted faces only when the full input,
including camera-relative positions, matched. The old stationary warehouse
runs saved 0.083 ms/frame in conversion. In three later warehouse runs the
render eye moved laterally by ±0.18 blocks, twice per measured window.
The orders were ABBA, BAAB and ABBA, with EE9 enabled only in B. None of
1,902,712 tested faces could be copied across the 726 measured B frames.
The conversion cost increased by 0.1931, 0.1923 and 0.1952 ms/frame.
Pooled FPS moved from 17.245 to 17.196. The consistent cost and zero hits
on translation outweigh the small stationary saving. Remove the exact
block cache and keep ordered face runs that read live positions.

### DX9 shelf buffers and framed items in the shopping centre

Build `b2f545a995` recorded three complete client captures on the GMA3150
with software VP at 1024×600. The player reconnected between captures.
The same starting pose, ±0.18-block lateral motion and ±6° yaw sweep
were used in each window. All 2,679 measured frames changed eye position.
Each run included four rounds of four variants, with 0.5 s of warmup
and at least 7 s measured per window. Rounds were ABDC, BCAD, CDBA, DACB.
The second run reversed the entire sequence.

A included the accepted shelf culling and shared CPU templates from
`f1a4f0209a`. B added shelf vertex buffers, C added item frame templates,
and D added both. All arms kept EE9 off. FPS uses total measured frames
divided by elapsed time between the measurement and end marks. The pooled
row weights by measured duration. These results compare against A in the
same executable. They do not measure the change since 0.1.

| Capture UTC on 2026-12-12 | A FPS | B FPS | C FPS | D FPS | D vs A |
| --- | ---: | ---: | ---: | ---: | ---: |
| 15:55:42 | 7.218 | 8.290 | 7.410 | 8.495 | +17.69% |
| 15:59:38 | 7.405 | 8.340 | 7.526 | 8.535 | +15.26% |
| 16:03:38 | 7.365 | 8.279 | 7.506 | 8.505 | +15.48% |
| Pooled | 7.329 | 8.303 | 7.481 | 8.512 | +16.13% |

| Mean ms/frame unless noted | A | B | C | D |
| --- | ---: | ---: | ---: | ---: |
| Measured frames | 620 | 704 | 634 | 721 |
| Elapsed time per frame | 136.44 | 120.44 | 133.68 | 117.49 |
| p99 frame duration | 148.84 | 129.28 | 144.68 | 128.62 |
| Entity geometry | 18.41 | 18.37 | 15.82 | 15.84 |
| Framed items within geometry | 5.21 | 5.19 | 2.61 | 2.64 |
| DX9 entities pass including block entities | 54.21 | 39.92 | 54.14 | 40.00 |
| Dynamic entity conversion | 26.04 | 13.49 | 25.97 | 13.55 |
| Dynamic entity submission | 26.57 | 25.01 | 26.60 | 25.02 |
| Terrain solid | 32.47 | 32.53 | 32.51 | 32.48 |

Each client frame appeared in the slow-frame records at this frame rate.
The p99 uses nearest rank over frame wall times in the measured windows,
excluding warmups. The DX9 spans include time spent waiting in the driver.
Nested timings overlap. There were no per-pass GPU timestamps.

Keep both changes. B beat A by 13.28% overall. C beat A by 2.07% and
D beat B by 2.51%. Both additions improved FPS in each of the 12 rounds,
including when combined. Inside D, 22,051 of 30,703 framed item draws
reused CPU templates, representing 57.61% of their source vertices.
The FIXED context has its own cache of up to 1024 models and 4 MiB of
vertices. The key includes orientation and scale. Translation and light
are applied on replay. Animated, foil, special and conditional models
stay live. Maps keep their separate renderer.

All variants prepared 43,952 shelf vertices per frame. B and D used
resident buffers for 36,104 (82.14%) with zero new uploads in measured
windows. This tests warm reuse. The fallback CPU stream is still built.
The buffer lookup and draw-list span within conversion averaged 0.068 ms.
The shelf buffers took 13, 43 and 44 draws per frame respectively, stable
within each connection. The stream order and buffer layout determine
which adjacent ranges can merge. The captures do not identify individual
batch breaks. Avoid reordering live items to chase a lower draw count.

Both VP modes use full-precision shelf buffers capped at the smaller of
4 MiB and 1/16 of the mesh budget. A frame can upload up to 512 KiB.
Slots depend on the template, block, placement and light. Visibility
and the world transform are recomputed every frame. On misses, capacity
pressure or allocation failure the dynamic path draws the missing items.
Device resets, atlas presence changes and world clears invalidate buffers.

Process resident memory at the end of the three captures was 497.2,
527.0 and 549.7 MiB. The growth between connections is unattributed.
A through D shared one process with retained caches, so these samples
cannot measure memory per variant or establish a leak. These captures
also do not establish HWVP speed, cold upload cost or visual correctness.

### DX9 frame bodies and framed item buffers in the shopping centre

Three complete GMA3150 SWVP captures on `45590e3585` used the same initial
pose and repeated the lateral motion and turn. All 162 trial marks matched
the log, including 48 measured windows. The camera moved in all 2,862
measured frames. Each arm had four seven-second windows per run. The
half-second warmups are excluded. FPS is frames divided by elapsed time.

| Variant | Run 1 | Run 2 | Run 3 | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A, previous caches with the invisible frame skip | 8.368 | 8.358 | 8.248 | 8.325 | — | 140.11 |
| B, frame body templates and buffers | 8.585 | 8.546 | 7.801 | 8.311 | −0.16% | 198.99 |
| C, framed item buffers | 8.559 | 8.507 | 8.413 | 8.493 | +2.02% | 135.23 |
| D, both | 8.759 | 8.784 | 8.548 | 8.697 | +4.47% | 137.22 |

Keep both. D beat A, B and C in each of the 12 rounds. D versus C
isolates the body path with item buffers active and gained 2.40%.
B beat A in 11 rounds. The second window of run 3 (B) fell to 5.971 FPS.
At 9.6–14.6 seconds the system CPU gauge exceeded the process gauge by
0.92–0.99 logical cores. Solid terrain averaged 51.0 ms in the window
against 35.3–35.8 ms in the other B windows of that run. The capture
cannot identify which other process was busy. The table retains all data.
Excluding that entire four-arm round as a sensitivity check gives B +2.24%,
C +1.98% and D +4.62% versus A.

A to D reduced elapsed time from 120.12 to 114.98 ms/frame, frame scan
from 1.53 to 0.68 ms and dynamic conversion from 13.77 to 9.53 ms.
Dynamic submission rose from 25.12 to 25.49 ms. Nested timers overlap.
D used resident buffers for 3,407,800 body vertices (100%) and 4,842,624
of 8,404,864 item vertices (57.62%), without new uploads in these windows.
This measures warm reuse on SWVP. Hardware VP and visible output need
separate checks.

All six world snapshots contain 434 frames, 42 armour stands, 20 hopper
minecarts, 17 paintings and 1,032 block entities including 267 shelves.
Across 3,101 frames including warmup, all 73 invisible frames were occupied.
Their bodies contributed zero vertices and their contents produced 93,362
nonempty item draws before DX9 batching. There were no maps or empty
invisible frames to test. In D, 6.57 stands and 11 paintings on average
survived culling. Their CPU preparation plus live conversion averaged 0.99
and 0.20 ms respectively, excluding shared submission. Twelve uncached
framed items contributed 4,840 vertices per measured frame. Across the
full files, potion items accounted for 71.2% of uncached item vertices.

### Live model selection for items in frames and on shelves

Three complete N455 / GMA3150 HAL SWVP captures on `7b476007cd` used the
same initial pose in the mall on December 13. The previous frame test
started at a different pose. Compare within this series only. Each file
has four balanced rounds with the same camera motion in every arm. All
2,929 measured frames include camera translation. Pool frames over elapsed
measured time, retaining all 48 windows. The last column uses the 99th
percentile of frame wall times in the measured windows.

| Variant | Run 1 FPS | Run 2 FPS | Run 3 FPS | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A, previous frame and shelf buffers | 8.269 | 8.420 | 8.398 | 8.362 | — | 128.71 |
| B, reuse after frame item selection | 8.508 | 8.658 | 8.645 | 8.603 | +2.88% | 126.22 |
| C, reuse after shelf item selection | 8.565 | 8.728 | 8.734 | 8.676 | +3.75% | 127.02 |
| D, both | 8.813 | 9.011 | 9.011 | 8.945 | +6.97% | 121.02 |

Keep D. B and C each beat A in all 12 rounds. D beat A, B and C in
all 12, saving 6.86–8.63 ms/frame over A by round. Mean elapsed time fell
from 119.58 to 111.79 ms/frame. Framed item preparation fell from 2.63
to 1.29 ms, shelf preparation from 6.20 to 4.25 ms and dynamic conversion
from 10.22 to 6.78 ms. Total submission fell from 26.99 to 26.54 ms.
Submission includes driver work and waits. Timers overlap.

The additional path selects the model and tints live and reuses the local
vertices only if the result matches. In D, another 4,790 framed item and
6,984 shelf vertices per frame used templates. On shelves this covered
three potions at 576 vertices each and nine splash potions at 584 each.
Nine special banners still used the live path. Resident buffer coverage
of source vertices rose from 57.15% to 99.55% for framed items and from
81.67% to 97.98% for shelves. Mean visible item counts stayed close to
42 and 158 respectively. All 73 invisible frames emitted zero body
vertices. This measures warm reuse with a moving camera. It does not
isolate first-appearance costs or establish a result for HWVP.

### Early back faces for DX9 items on SWVP

The three December 13 mall profiles on `421a2a418b` match the Chell 1.8b
GMA3150 HAL SWVP log, including all 162 trial marks. Every file completed
four balanced rounds at the same viewpoint. All 3,070 measured frames
include lateral translation. The client loaded 436 frames, including 73
invisible frames with no body geometry. Do not combine this series with
the earlier model trial at a different viewpoint.

| Variant | Run 1 FPS | Run 2 FPS | Run 3 FPS | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A, resident buffers | 8.871 | 8.957 | 8.956 | 8.928 | — | 124.05 |
| B, direct submission | 8.932 | 8.942 | 8.981 | 8.952 | +0.26% | 122.20 |
| C, B with shelf filtering | 9.144 | 9.170 | 9.225 | 9.180 | +2.82% | 118.58 |
| D, C with framed item filtering | 9.245 | 9.257 | 9.317 | 9.273 | +3.87% | 116.94 |

Keep D. D beat A, B and C in all 12 rounds. Mean elapsed time fell from
112.01 to 107.84 ms/frame, with dynamic submission down from 27.09 to
23.23 ms. C over B gained 2.55% and D over C gained 1.02%, each in 12
of 12 rounds. B alone beat A in six rounds. The first A window included
a 210.85 ms frame. The table retains every frame. Omitting the entire
first four-arm round gives B +0.02% and D +3.58% over A. Direct submission
enables filtering but has no clear separate win here.

| D, post-atlas resident vertices | Tested | Skipped | Skipped per frame | Filter ms/frame |
| --- | ---: | ---: | ---: | ---: |
| Shelves | 31,924,656 | 12,682,356 (39.73%) | 16,176 | 1.083 |
| Framed items | 7,154,416 | 2,885,504 (40.33%) | 3,680 | 0.295 |

All direct calls succeeded. In D, 15,567,860 vertices were skipped out of
39,079,072 tested (39.84%). Mean shelf item counts were 151.53 in A and
151.56 in D. Framed items averaged 38.68 in both. The additional filter
time is already inside the submission measurements. The experiment used
the same memory for all arms, so it does not measure incremental memory
pressure, cold setup or native raster correctness. HWVP was unchanged.

### Deferred shelf copies and ordered direct draws on SWVP

All 162 marks in the December 13 10:43, 10:46 and 10:49 UTC mall
captures match the GMA3150 SWVP log for `b8d8ed049e`. The four balanced
rounds per file contain 3,421 measured frames across all three runs.
Every measured frame included lateral camera translation. The viewpoint
differs from the preceding back-face trial. Compare within this series.

| Variant | Run 1 FPS | Run 2 FPS | Run 3 FPS | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A, both back-face filters | 9.919 | 10.008 | 9.928 | 9.952 | — | 109.25 |
| B, defer shelf copies | 10.174 | 10.239 | 10.182 | 10.198 | +2.48% | 110.55 |
| C, group direct draws | 10.062 | 9.905 | 10.000 | 9.989 | +0.37% | 158.65 |
| D, both | 10.263 | 10.350 | 10.276 | 10.296 | +3.46% | 105.12 |

Keep D. Elapsed time fell from 100.48 to 97.12 ms/frame. D beat A in
all 12 rounds and B in 11 (+0.96% pooled over B). B beat A in 11 and C
beat A in 10. All frames are included. In run 2 the C window of round 1
overlapped two samples with almost one logical CPU of additional system
load outside the process. Omitting that whole four-arm round gives
C +1.28% and D +3.51% over A. The samples cannot identify the process.

D avoided copying 33,980,996 shelf vertices (39,014/frame). None needed
restoration during measurement. Shelf preparation dropped from 4.01 to
2.16 ms/frame. Shelf draws fell from 54.73 to 38.30 per frame and
framed item draws from 12.25 to 9.61. All direct submissions succeeded.
D joined 14,327 extra shelf ranges and 2,334 extra framed item ranges.
Fully filtered ranges explain why joined ranges and saved calls can differ.
Shelf items averaged 148.36 in A and 148.39 in D, framed items 32.93 and
32.92. All 73 invisible frames contributed zero body vertices.

Inclusive dynamic conversion fell from 6.41 to 5.77 ms/frame and
submission from 21.07 to 20.21 ms/frame. These are CPU measurements
including driver waits. The captures do not test cold misses, visual
equivalence, or HWVP.

### Deferred frame copies on SWVP

The three December 13 11:36, 11:40 and 11:44 UTC mall captures from
`777a497150` match all 162 trial marks in the N455/GMA3150 log. All
3,460 measured frames used lateral camera motion. Each capture completed
four balanced rounds with the same starting eye and view.

| Arm | FPS 1 | FPS 2 | FPS 3 | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A, accepted stream changes | 10.197 | 10.232 | 10.238 | 10.222 | — | 108.64 |
| B, framed item copies | 9.993 | 10.286 | 10.302 | 10.194 | −0.28% | 156.81 |
| C, body copies | 10.257 | 9.857 | 10.283 | 10.132 | −0.89% | 152.47 |
| D, both | 10.280 | 10.313 | 10.320 | 10.304 | +0.80% | 105.00 |

Keep D. Elapsed time fell from 97.83 to 97.05 ms/frame. D beat A in
11/12 rounds and B and C in 10/12 apiece. Item preparation was faster
in all 12 comparisons of B against A and D against C. The frame scan
was faster in 11/12 comparisons of C against A and D against B.
The table includes every window. During B in run 1 and C in run 2
the system used up to 0.95 and 0.97 logical cores outside the process.
Omitting the two entire rounds with mean outside load above 0.25 cores
gives B +0.50%, C +0.41% and D +0.87% over A. CPU samples alone cannot
identify the cause.

D deferred 7,589,672 framed item vertices and 3,891,048 body vertices.
Misses restored 16,836 item vertices and zero body vertices. The remaining
saving was 13,117 copied vertices/frame. Item preparation fell from 1.008
to 0.583 ms and the frame scan from 0.659 to 0.539 ms. D made 27,892 item
and 46,322 body bounds queries. All arms drew 53 bodies per frame and
about 32.92 items, including 20.92 in invisible frames. The 73 invisible
frames contributed no body geometry. Maps and HWVP were untested.

All 20 hopper minecarts survived the visibility checks every frame. In D
their 4,960 vertices cost 1.556 ms in preparation and 2.078 ms in DX9
conversion. Another 10,225 live block-entity vertices cost 2.259 ms in
conversion. Dynamic submission includes additional driver time common
to multiple sources and cannot be divided by these vertex counts.

### Shared cart models and uniform faces on SWVP

All five December 13 mall profiles from `cdf7422b35` match all 270
trial marks in the Chell 1.8b GMA3150 log. The same starting eye and
angles, alternating orders and continuous lateral motion cover 5,823
measured frames across 80 windows. Rates use frames divided by elapsed
measurement time. The table includes every window.

| Arm | FPS 1 | FPS 2 | FPS 3 | FPS 4 | FPS 5 | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A, accepted frame copies | 10.157 | 10.283 | 9.913 | 10.274 | 9.932 | 10.112 | — | 116.13 |
| B, shared carts | 10.268 | 10.308 | 9.951 | 10.060 | 9.994 | 10.116 | +0.04% | 120.71 |
| C, uniform faces | 10.505 | 10.671 | 10.289 | 10.684 | 10.289 | 10.487 | +3.71% | 113.43 |
| D, both | 10.695 | 10.717 | 10.349 | 10.740 | 10.354 | 10.571 | +4.54% | 111.21 |

Keep D. Time fell from 98.89 to 94.60 ms/frame. C and D each beat A
in 20/20 rounds. B beat A in 17/20 rounds. D beat C in 19/20 rounds
and all five files (+0.80% pooled). The C window of round 1 in run 1
and the B window of round 2 in run 4 coincided with high system CPU
load outside the process. As a sensitivity check, excluding both entire
rounds with mean outside load above 0.25 cores leaves B +0.43%,
C +3.75% and D +4.32% over A. CPU samples cannot identify the cause.

Cart preparation improved in all 20 comparisons for both B vs A and
D vs C. D reused 19 poses and 2,432 display vertices per frame. All
20 hopper minecarts still supplied 4,960 vertices/frame. Their CPU
preparation fell from 1.556 to 1.086 ms. D hit 6,330,990 of 7,240,924
uniform faces (87.43%) under translation. Total conversion fell from
6.272 to 3.052 ms, including carts (2.073 to 1.099), stands (1.319 to
0.359) and live block entities (2.268 to 1.108).

Dynamic submission in D still takes 21.14 ms/frame including 10.22 ms
for resident shelf items and 2.70 ms for framed items. Their selection
and packing takes 1.32 ms within those times. They send 23,254 and
5,364 vertices/frame in 44.18 and 22.13 draws respectively. No direct
submission failed. All 73 invisible frames emitted zero body vertices.
These timings include CPU driver waits. Native raster correctness and
HWVP were outside this series.

### SWVP resident item layout

Four December 13 shopping centre captures from `bb4310f862` match
all 216 marks in the N455/GMA3150 log. The player stayed put and the
render eye translated on all 4,949 measured frames. All 64 windows
completed. Each file used four balanced rounds, with reversed order
in the second and fourth files. Rates include every measured frame.

| Arm | FPS 1 | FPS 2 | FPS 3 | FPS 4 | Pooled FPS | vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A, shared models and faces | 10.784 | 10.983 | 10.760 | 11.031 | 10.890 | — | 111.00 |
| B, compact textures | 10.919 | 11.031 | 10.847 | 11.122 | 10.980 | +0.83% | 107.62 |
| C, shared origins | 10.915 | 11.035 | 10.838 | 11.096 | 10.971 | +0.75% | 108.40 |
| D, both | 11.032 | 11.173 | 10.916 | 11.235 | 11.089 | +1.83% | 106.81 |

Keep D. It beat A in 16/16 rounds and each of B and C in 15/16.
Both changes separately improved FPS in every file. The dynamic
submission timer improved in all 16 comparisons for each change with
the other switch both on and off. D cut mean frame time from 91.83
to 90.18 ms. The slowest measured frame was 133.61 ms in D, even
though its nearest-rank p99 improved.

| Per measured frame | A | B | C | D |
| --- | ---: | ---: | ---: | ---: |
| Shelf item calls | 11.59 | 9.59 | 9.26 | 7.67 |
| Framed item calls | 9.71 | 6.63 | 7.55 | 2.09 |
| Texture breaks | 7.47 | 0 | 7.47 | 0 |
| Origin breaks | 10.19 | 10.21 | 3.15 | 3.11 |
| Direct item vertices sent | 28,867 | 28,870 | 27,738 | 27,743 |
| Shelf and framed item submission, ms | 10.64 | 10.16 | 10.11 | 9.55 |
| All dynamic submission, ms | 18.59 | 17.88 | 18.12 | 17.38 |

D used compact textures for all 34,678,300 directly submitted item
vertices. It joined 13,712 geometry-buffer transitions and reused
nearby origins for 19,837,088 source vertices. The origin also changes
the conservative back-face margin. D sent about 1,125 fewer vertices
per frame than A while drawing 143.96 vs 143.94 shelf items and 32.76
framed items in both arms. All 73 invisible frames emitted zero body
vertices. No direct or layout fallback or stale page was recorded.
Verify tile recycling and image quality separately on native DX9.

All arms rebuilt the resident buffers before each measurement. Every
warm-up uploaded 47,184 vertices. Mean cumulative buffer preparation
over a warm-up was 23.17 / 24.37 / 23.34 / 24.19 ms for A/B/C/D.
Including the warm-up frames gives D +1.55% over A. The geometry
reset retains atlas contents and does not measure a cold atlas.

The five preceding live captures and these four captures share the
same initial camera position and angles. The previous D averaged 66.31
item calls per frame and this A averaged 21.30. Upload history can
change buffer origins, adjacency and tile placement. Only the layout
trial reset the geometry every window. The series cannot isolate the
cause of that difference. Use within-capture comparisons for speedups.

### SWVP item plane tests

The three December 14 GMA3150 captures from `8453bec535` completed all
48 windows, matching 162 log markers. The starting eye and angles agree
across the three captures without adjustment. The player stayed still
and the render eye translated on all 3,623 measured frames (3,910 with
warm-up). A disconnect and device resets in the log fall between tests.
This view differs from the layout trial, so compare within this build.

| Arm | FPS 1 | FPS 2 | FPS 3 | Pooled FPS | vs A | Wins vs A | p99 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A, accepted layout | 10.573 | 10.721 | 10.803 | 10.699 | — | — | 101.87 |
| B, local cells | 10.626 | 10.695 | 10.794 | 10.705 | +0.061% | 5/12 | 101.00 |
| C, tilted planes | 10.617 | 10.722 | 10.807 | 10.715 | +0.153% | 6/12 | 100.39 |
| D, both | 10.614 | 10.721 | 10.790 | 10.708 | +0.089% | 7/12 | 100.17 |

Keep A. Both new checks ran, with zero untracked planes, stale pages,
direct or layout fallbacks. B classified about 12,320 candidate quads
per frame and C only 56. D tested 49,507 vertices and sent 28,709
versus 49,494 and 28,885 in A. A's existing test already skipped
20,608 vertices per frame. D sent only 0.61% fewer than A. Selection
and packing rose from 1.293 to 1.315 ms, inside a combined resident
item submission time of 10.577 vs 10.533 ms. Cumulative classification
during warm-up averaged 4.30 / 9.69 / 4.45 / 9.89 ms for A/B/C/D.
The arm-switch reclassification was specific to this trial.

The first A window spent 1.43 ms/frame on framed item preparation
versus 0.69 over the other eleven A windows. Keeping every measurement
gives the rates above. Removing the entire first four-way round as a
sensitivity check gives B −0.12%, C +0.05% and D −0.002% versus A.
The small differences do not justify the extra code or setup.

With resident buffers retained between windows, 104,183,536 out of
104,333,944 directly submitted item vertices used the compact atlas.
A averaged 10.96 item draws. All 73 invisible frames emitted zero body
vertices. A still spent 8.61 ms on resident shelf items, 2.33 ms on
shelf preparation and 3.25 ms on block entity preparation. The block
entity pass includes several sources and cannot attribute those timings
to a single model type.

### Mall visibility, SWVP, 14 December

Build `ca36f21475`, GMA3150. All 601 trial markers matched the log. Seven
normal captures contained 13,225 frames, 12,569 after warm-up. The first
six used the same camera anchor, vanilla models and a saved Async setting.
Every indoor window measured 4.5 s of yaw, then 4.5 s of the same yaw
with lateral movement. Rates use total measured frames over elapsed
time within each condition. All rounds are included.

| Renderer | Turn in place, FPS | Moving eye, FPS | Static draws, moving |
| --- | ---: | ---: | ---: |
| Culling off | 10.611 | 10.641 | 39.17 |
| Sync | 11.320 | 11.317 | 39.21 |
| Async | 11.504 | 10.449 | 39.18 |
| Coverage A, Async | 11.393 | 10.552 | 39.14 |
| B, shelf wall scan | 11.454 | 10.501 | 39.20 |
| C, static buffer clipping | 11.506 | 10.649 | 33.44 |
| D, B and C | 11.422 | 10.608 | 33.45 |

**Modes.** Async beat Sync in 18/18 fixed-eye rounds. Sync beat Async
in 18/18 translated rounds, median difference 6.08 ms. One translated
Async window averaged 126.62 ms with solid terrain at 49.48 ms versus
about 37 ms normally. Use paired medians alongside pooled FPS. The
worker was present, but its position guard passed in 0/854 translated
Async frames and 939/939 fixed-eye frames. Ordinary block wall checks
hid 103.7 models per frame at a fixed eye and zero when translated.
Frame bodies rose from 21.2 to 59.7 and live block vertices from 6,401
to 11,034. Sync retained 21 bodies and hid 104.2 block models while
moving. A change in camera angle alone cannot explain the difference.

**Keep C.** With the same Async mode, the static submission timer fell
in 24/24 C versus A phase pairs, by 0.086 ms in yaw and 0.097 ms moving
on average. D beat B on this timer in 23/24 pairs. C trimmed 379
vertices per moving frame. Whole-frame gains were smaller than the
pooled percentages suggest. Median savings were 0.257 and 0.116 ms.
Two unusually slow windows in the last run affected both A and B.
C beat A on frame time in 9/12 yaw and 8/12 translated rounds.

**Remove the full B scan.** Moving, it tested 142.7 shelf items using
2,234 voxel probes per frame and hid 10.75 items (5,659 source
vertices). Shelf preparation grew from 2.30 to 3.87 ms. The resident
shelf timer fell from 9.04 to 7.78 ms. B won only 1/12 moving rounds
against A and D won 1/12 against C. There were no exhausted shelf
budgets, stale pages or direct draw fallbacks.

**Roof diagnostic.** Looking down through the roof, Off, Sync and Async
gave 15.09, 18.19 and 17.97 FPS. Both changes together reached 19.38
with Sync and 19.09 with Async. All 36 queried shelf items were hidden
in 109 probes, avoiding 5,820 submitted vertices. Static clipping took
3,176 vertices to 1,584. There was no isolated B or C roof arm. Facing
the sky, Sync and Async were near 77.5 FPS. Nine pink banner shelf items
still generated 864 vertices every frame, even facing up. Special item
renderers bypass the ordinary quad bounds check. The whole shelf pass,
including scanning and resolution, took about 2.23 ms facing up. The
capture cannot assign that whole cost to the banners.

### SWVP wall checks, 14 December

GMA3150, build `68704e923f`, vanilla models and cave culling on. The
four completed profiles match the log, including all 307 trial markers
and 10 terrain snapshots. There were 7,899 frames, 7,565 measured.
The indoor captures at 13:46:13, 13:49:11 and 13:52:07 UTC had the same
anchor and four balanced rounds each. They kept Async throughout.
Each window paired 4.5 s turning in place with 4.5 s turning and sliding
sideways. Rates include all measured frames and elapsed time.

| Variant | Turning, FPS | Moving, FPS | Geometry, ms moving | Convert, ms moving | Dynamic submit, ms moving |
| --- | ---: | ---: | ---: | ---: | ---: |
| A, accepted static clipping | 11.589 | 10.889 | 8.93 | 3.20 | 19.85 |
| B, shelf checks | 11.721 | 11.002 | 9.46 | 3.06 | 17.98 |
| C, translated eye checks | 11.575 | 12.077 | 9.36 | 0.98 | 13.75 |
| D, both | 11.839 | 12.374 | 9.89 | 0.84 | 11.67 |

**Keep both.** D beat A in 12/12 translated rounds, saving a median
10.88 ms per frame. The three A to D pairs were 10.838 to 12.364,
10.926 to 12.381 and 10.902 to 12.378 FPS. C beat A in 12/12 translated
rounds and did no extra work at a fixed eye. The shelf pass won 11/12
rounds against A in each phase and 12/12 against C in each phase.
D versus C saved a median 2.06 ms turning and 1.92 ms moving. These
comparisons measure the same scene. The earlier Sync runs used a
different build and camera.

The worker was present in every indoor frame. The same-position guard
passed in all 2,554 fixed-eye frames and none of the 2,530 translated
ones. D saved 32 frame bodies, 19.69 contents, 20 carts, 15.22 stands
and 82.05 dynamic block queries per moving frame, 168.95 positives in
255.65 checks. Some of those checks concern different parts of one
entity. The first four groups saved 15,422 source vertices. Live block
vertices fell from 10,311 to 6,057. The shelf pass saved another 20.74
items and 6,745 source vertices, with 228 world lookups per frame.
There were no exhausted budgets, stale pages, invisible frame body
vertices or layout fallbacks. At a fixed eye D still drew 20 carts and
23.70 framed items per frame. The indoor registry snapshots contained
436 frames, 46 armour stands, 20 hopper minecarts and 17 paintings.
There were no ordinary living mobs in those snapshots.

**Roof.** One capture at 13:40:12 UTC, five seconds per direction and
variant. Looking down, the shelf pass raised Sync from 18.75 to 20.22
FPS and Async from 18.49 to 19.84. It hid 36 shelf items behind blocks
using 73 probes and seven world lookups per frame. The frustum removed
nine special items (864 vertices) in both directions. No shelf items
remained. Sync still submitted 48 live block vertices and zero framed
items, Async 156 and 7.8 respectively with shelves enabled. This short
stationary trial does not measure either mode in motion.

**Terrain handoff.** Eye Y = −10.096. All five down snapshots had 24
selected sections, 140 resident ranges, zero cold draws and 79,904 of
79,904 vertices attributed. The final solid and cutout intervals were
intersected with their source section slices once per direction.

| Section base Y | Contributing sections | Vertices looking down | Vertices looking up |
| ---: | ---: | ---: | ---: |
| −16 | 4 down, 1 up | 9,528 | 384 |
| −32 | 11 | 60,916 | 0 |
| −48 | 1 | 364 | 0 |
| −64 | 6 | 9,096 | 0 |

70,376 vertices (88.1%) came from sections strictly below the camera's
16-block band. The solid span was 25.14–25.36 ms down and 0.19 ms up.
This establishes submitted geometry, not visible pixels or individual
floors. Software vertex processing precedes depth rejection. Inspect
the section graph's face connectivity and the ranges retained by
`SolidCache::update`. The diagnostic did not change terrain selection.

In `renderer/legacy/frame.rs`, Cave Culling calls `start_occlusion`
and feeds the section graph to `sections.walk`. The graph in
`gfx/occlusion.rs` follows connections between open faces of 16³ sections.
An opening elsewhere in a section can keep sections under an opaque
roof reachable. The current section can also contain geometry below the
eye. `renderer/legacy/compat.rs` reports GPU occlusion unavailable.
For Solid, trace which entry and exit faces admit each lower section,
whether the graph is current and which selected groups reach the final
draw ranges. Compare the same roof with and without Cave Culling, and
count geometry after cluster clipping. Keep dirty sections and uncertain
paths visible. No changes to terrain are part of the entity trials.

### Async and Sync in the mall and around mobs, 14 December

GMA3150 SWVP, 1024 × 600, build `6607adf056`, vanilla, Cave Culling on,
precheck 64, motion enabled. All five captures completed. The 450 trial
markers matched the log, including 10,200 frames with 9,516 measured.
The first three captures at 14:45:05, 14:47:51 and 14:50:51 UTC used
one mall pose. The 14:57:58 and 15:00:16 captures tested a group of
68 cows behind a wall and in view. The two mob scenes have four rounds
each in a single recording. They do not represent four independent runs.

In this build A was accepted Async, B accepted Sync, C extended Async
and D extended Sync. Both controls included the shelf test. A already
included the translated eye checks for frames, carts, stands and dynamic
block models. The mall extension checked surviving decorations and
other small models. The mob extension instead checked complete posed
CPU models including equipment. Rates use total frames over elapsed
time. Wins compare four-arm rounds within a capture and phase.
Positive median savings mean that C took less time than A.

| Scene | Camera | A FPS | B FPS | C FPS | D FPS | C vs A | C wins | Median saved, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Mall | Turn | 12.054 | 11.962 | 12.336 | 12.048 | +2.34% | 9/12 | 2.21 |
| Mall | Move | 12.335 | 12.194 | 12.432 | 12.092 | +0.78% | 2/12 | −0.31 |
| Behind wall | Turn | 24.706 | 24.045 | 25.888 | 24.294 | +4.78% | 4/4 | 1.84 |
| Behind wall | Move | 20.104 | 24.026 | 23.963 | 23.986 | +19.19% | 4/4 | 7.74 |
| In view | Turn | 19.898 | 19.671 | 19.210 | 19.172 | −3.46% | 0/4 | −1.85 |
| In view | Move | 20.421 | 19.724 | 19.826 | 19.096 | −2.91% | 0/4 | −1.61 |

**Mall.** With a fixed eye C rejected 18.52 cart models and
9.90 framed items per frame in the added pass, with 6,913 fewer source
vertices across carts, frames and stands. Dynamic conversion fell
from 1.79 to 0.78 ms and dynamic submission from 12.65 to 10.53 ms,
while geometry preparation rose from 8.79 to 9.61 ms. Retest the two
largest contributors by themselves. During motion A already removed
168.88 components or block queries per frame. The new painting pass
saved just 80 vertices at the cost of 265 world lookups. No boats,
cushions or drops were hidden. Retire these extra passes. Do not extend
Sync. Its extra tests found no additional hidden models in the mall.

All windows remain included. In the first moving A window the rate
fell to 9.95 FPS, Solid rose to 38.54 ms and system CPU outside the
process averaged 0.81 cores. C in that round managed 12.43 FPS, 31.38 ms
and 0.10 cores respectively. This accounts for the sign change between
the mean and paired median. It does not identify another process.
With the existing motion checks A beat B in 11/12 moving rounds.

**Mobs.** When moving behind the wall A and C both built 16,320
vertices per frame. C rejected 67.60 of the 68 models, leaving about
96 vertices. Conversion fell from 1.88 to 0.04 ms, submission from
6.00 to 0.10 ms. Ordinary Sync already reached 24.03 FPS in this
scene. At a fixed eye A still submitted 16.94 models, C only 0.17.
With the group visible C made 68 extra queries and hid zero models.
The moving mob preparation span rose from 4.48 to 5.60 ms. D also
lost all four visible rounds in each phase against B. Keep the full
Async scan only as a test reference. Compare a per-pass limit on
unsuccessful probes against it. Keep Sync on its existing path.
No outline, beam, device fallback or exhausted mob budget was observed.
Validate those exceptions separately. This data says nothing about
the HWVP cost of the new checks.

### Entity coverage on both VP paths, 15 December

**Inputs.** `6f2d40d398`, four captures per adapter. All 720 experiment
marks matched the logs. Both clients used vanilla models, Async, a
precheck limit of 64, cave culling and the motion switch. All eight
files closed normally. Scene counters covered 44,369 frames, including
32,744 measured frames. There were no invisible-frame body vertices,
layout fallbacks or unaccounted mob vertices in measured windows. The
test switched to Sync only for B in the mob trials. Each cell below is
total frames divided by total measured time across four windows.

**Mall.** The comparator is the previous per-device policy at
`679df3c1c7`. It already has the three CPU changes and shelf and
translated-camera checks on SWVP. This series does not compare against
release 0.1. Turn means yaw at a fixed eye. Move adds translation.

| Wall trial, FPS | A previous | B CPU | C + shelves | D + decor | D / A | D / C |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA3150 turn | 10.930 | 11.082 | 11.258 | 11.667 | +6.75% | +3.64% |
| GMA3150 move | 11.667 | 10.544 | 10.711 | 11.718 | +0.44% | +9.40% |
| Radeon 4570 turn | 54.422 | 68.694 | 69.765 | 69.991 | +28.61% | +0.32% |
| Radeon 4570 move | 47.797 | 61.143 | 62.708 | 68.954 | +44.27% | +9.96% |

On Radeon, D won all four rounds against A in each phase. While moving,
geometry fell from 5.53 to 4.13 ms, conversion from 3.05 to 0.52 ms,
dynamic submit from 0.74 to 0.33 ms. D rejected 20 shelf draws and
222.9 additional decoration candidates per frame. On GMA3150, D won
4/4 against A at a fixed eye and 2/4 moving. Both SWVP arms already
performed about 169 decoration rejections per translated frame.
D beat C in 4/4 moving rounds on each adapter.

The CPU trial disabled extra wall checks. Each percentage gives full
CPU preparation relative to the same path without that one change.

| Full vs omitted | GMA3150 turn | GMA3150 move | 4570 turn | 4570 move |
| --- | ---: | ---: | ---: | ---: |
| Deferred copies | +5.25% | +1.89% | +10.59% | +9.28% |
| Shared cart poses | +0.34% | −0.11% | +1.33% | +0.52% |
| Uniform face conversion | +2.10% | +3.25% | +2.65% | +6.65% |

Keep shared preparation in the regression build. Deferral and uniform
conversion won 4/4 in both phases on both machines. Cart sharing won
3/4 per phase on GMA3150 and reduced moving geometry from 9.32 to
8.92 ms, but the FPS result there is inconclusive. Retest it in the
full path. Keep user-memory submission and the related item layout,
side tests and static range clipping specific to SWVP.

**Living models.** A uses ordinary Async. B uses Sync. C adds current
frame checks with backoff to Async. D tries every eligible model.

| Group, FPS | A | B | C | D | C / A |
| --- | ---: | ---: | ---: | ---: | ---: |
| GMA3150 wall, turn | 25.385 | 24.166 | 26.549 | 26.280 | +4.59% |
| GMA3150 wall, move | 20.426 | 24.023 | 24.398 | 24.148 | +19.45% |
| GMA3150 visible, turn | 20.184 | 19.738 | 19.830 | 19.631 | −1.76% |
| GMA3150 visible, move | 20.870 | 19.716 | 20.690 | 18.798 | −0.86% |
| 4570 wall, turn | 89.651 | 90.280 | 91.988 | 90.521 | +2.61% |
| 4570 wall, move | 87.205 | 90.334 | 89.375 | 88.710 | +2.49% |
| 4570 visible, turn | 73.296 | 73.408 | 73.621 | 73.870 | +0.44% |
| 4570 visible, move | 74.135 | 73.893 | 73.722 | 74.222 | −0.56% |

GMA3150 C rejected 67.65 of 68 models per moving frame behind the wall,
winning 4/4 against A. In open space it tried eight instead of 68 and
rejected zero. D lost 9.93% against A moving in the open. Keep C with a
live independent opt-out. Drop D.

**Radeon exception.** In the 11:31:37 UTC capture, moving Sync rejected
65.95 of 66 models. The extra C and D passes both rejected **zero**.
C tried eight and D tried all 66. Neither ran out of budget. Do not
attribute the +2.49% to successful mob rejection. A test with a one-block
wall reproduced the difference using the two recorded eye positions
and 181 shifts per position. If the wall started at x = −97, its centre
was 0.76 blocks ahead of the Radeon eye and 1.12 ahead of the GMA eye.
DX9 skips centres closer than one block to avoid near-plane errors.
Moving the synthetic wall one cell farther made both tests succeed.
The capture cannot establish the actual wall cells. Keep the safety
margin and count near skips in the control build. Prefer at least one
clear block between camera and wall for a future targeted wall test.

**GT 310M pacing report.** `frameskiping.hzperf` was a separate client
capture on the i7 M 640. It recorded 2,024 frames in 21.896 s or 92.44
FPS. The 21 health samples ranged from 69 to 118 FPS. The worst frame
took 38.92 ms. Its update span contained 14.96 ms in the upload queue.
Geometry took 2.26 ms, the entities pass 0.74 ms and the DX9 finish
span 0.60 ms in that frame. Only three recorded frame durations
exceeded 33.33 ms. The average finish span was 1.19 ms. This file has
no GPU timings or scan-out trace. CPU spikes alone cannot confirm
sustained 30 Hz output or identify a driver bottleneck. The control
suite reports per-window frame and successful Present return intervals,
finish and upload tails without adding GPU fences.

[Regression protocol and coverage limits](https://github.com/Mamsikas/horizon-legacy/blob/f002782c3c21e9dd8d8fa455a4e43de35bed87d0/docs/legacy-d3d9.md#dx9-entity-regression-suite)

### Entity regression suite, 15 December

The [test client](https://github.com/Mamsikas/horizon-legacy/commit/f002782c3c21e9dd8d8fa455a4e43de35bed87d0) recorded 13 complete
profiles. All 2,444 regression marks matched the three logs. There
were 489,356 frames including 50,523 warm-up, 202,711 standing,
49,806 walking and 186,316 diagnostic frames. The interrupted attempt
in the GMA log has no corresponding submitted profile. All measured
frames reported a successful presentation. No direct-draw fallbacks,
layout fallbacks, invisible frame body vertices or exhausted mob
budgets were recorded.

| CPU | GPU | Vertex processing | Resolution | Distance |
| --- | --- | --- | --- | ---: |
| Intel Atom N455 | Intel GMA 3150 | Software | 1024×600 | 2 chunks |
| AMD Athlon II M320 | Mobility Radeon HD 4570 | Hardware | 1366×768 | 9 chunks |
| Intel Core i7-640M | GeForce GT 310M | Hardware | 1366×768 | 9 chunks |

All runs used the default models, uncapped FPS, VSync off, Async Entity
Culling and both DX9 switches enabled. Standing tests alternated six
pairs of 50-second windows, with a separate three-second warm-up before
each window. Each shopping centre window split evenly between turning
in place and turning with lateral movement. The two server walks per
laptop were manual trips of about 150 seconds each. Route, server load
and chunk arrivals can differ. Only the GMA ran the single-player Solid
control. The extra tables use “mall” for the shopping centre. Compare variants on the same laptop.

A runs the 0.1 Entity path (`e976bb861b`). B runs the optimized path
in the same executable. Both share the device, terrain, boat depth fix
and profiler. FPS uses total measured frames divided by elapsed time.
Entity time combines CPU geometry preparation and the opaque DX9 entity
pass, including block entities. It excludes later translucent work.
The last two columns read A → B. P99 is the median of the per-window 99th percentiles. Smaller times are better.

| GPU | Scene | A FPS | B FPS | Change | Entity time, ms | Frame p99, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| GMA 3150 | Warehouse | 15.647 | 17.932 | +14.60% | 22.54 → 14.42 | 71.24 → 62.44 |
| GMA 3150 | Solid terrain | 44.544 | 44.266 | −0.62% | 0.51 → 0.55 | 29.09 → 28.93 |
| GMA 3150 | Shopping centre | 5.493 | 11.612 | +111.38% | 111.88 → 24.82 | 204.21 → 94.77 |
| GMA 3150 | Server walk | 16.441 | 17.320 | +5.35% | 11.34 → 8.83 | 103.74 → 96.02 |
| HD 4570 | Warehouse | 58.893 | 64.230 | +9.06% | 8.36 → 5.69 | 24.39 → 23.68 |
| HD 4570 | Solid terrain | — | — | Unmeasured | — | — |
| HD 4570 | Shopping centre | 23.819 | 72.726 | +205.33% | 29.81 → 5.67 | 52.00 → 22.05 |
| HD 4570 | Server walk | 55.437 | 68.737 | +23.99% | 7.36 → 4.76 | 38.31 → 28.62 |
| GT 310M | Warehouse | 77.675 | 77.348 | −0.42% | 6.01 → 4.35 | 16.02 → 15.12 |
| GT 310M | Solid terrain | — | — | Unmeasured | — | — |
| GT 310M | Shopping centre | 40.612 | 120.710 | +197.23% | 17.58 → 3.33 | 29.73 → 12.66 |
| GT 310M | Server walk | 81.082 | 94.501 | +16.55% | 5.60 → 3.67 | 21.33 → 17.59 |

The following table isolates the two phases of the shopping centre
captures. Both phases improved in all six pairs on all three devices.

| GPU | Camera | A FPS | B FPS | Change | Entity time, ms | Frame p99, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| GMA 3150 | Turn in place | 5.705 | 11.648 | +104.18% | 105.19 → 24.27 | 185.78 → 94.77 |
| GMA 3150 | Turn and move | 5.282 | 11.576 | +119.17% | 119.12 → 25.37 | 205.98 → 95.26 |
| HD 4570 | Turn in place | 25.014 | 73.013 | +191.88% | 27.87 → 5.53 | 48.73 → 21.82 |
| HD 4570 | Turn and move | 22.624 | 72.440 | +220.19% | 31.95 → 5.82 | 53.92 → 22.19 |
| GT 310M | Turn in place | 43.929 | 120.802 | +175.00% | 16.12 → 3.20 | 27.79 → 12.57 |
| GT 310M | Turn and move | 37.296 | 120.618 | +223.41% | 19.30 → 3.46 | 31.57 → 12.78 |

The slowest frames still matter. P99.9 follows the same per-window
convention. The long-frame percentage is the fraction of all measured
frames over 33.33 ms. DX9 finish includes EndScene and Present.

| GPU | Scene | A → B frames | A → B seconds | B wins | Mean frame, ms | Frame p99.9, ms | Frames over 33.33 ms | DX9 finish, ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA 3150 | Warehouse | 4,697 → 5,382 | 300.2 → 300.1 | 6/6 | 63.91 → 55.77 | 78.74 → 71.74 | 100.000 → 100.000% | 0.69 → 0.58 |
| GMA 3150 | Solid terrain | 13,366 → 13,282 | 300.1 → 300.0 | 2/6 | 22.45 → 22.59 | 57.27 → 62.10 | 0.569 → 0.934% | 0.48 → 0.48 |
| GMA 3150 | Shopping centre | 1,654 → 3,490 | 301.1 → 300.6 | 6/6 | 182.04 → 86.12 | 260.94 → 99.63 | 100.000 → 100.000% | 0.69 → 0.52 |
| GMA 3150 | Server walk | 2,476 → 2,599 | 150.6 → 150.1 | Manual | 60.82 → 57.74 | 114.61 → 106.68 | 94.184 → 93.651% | 0.77 → 0.84 |
| HD 4570 | Warehouse | 17,671 → 19,272 | 300.1 → 300.0 | 6/6 | 16.98 → 15.57 | 29.39 → 27.70 | 0.017 → 0.047% | 0.82 → 2.14 |
| HD 4570 | Shopping centre | 7,152 → 21,823 | 300.3 → 300.1 | 6/6 | 41.98 → 13.75 | 59.33 → 27.47 | 97.903 → 0.027% | 0.66 → 1.15 |
| HD 4570 | Server walk | 8,268 → 10,394 | 149.1 → 151.2 | Manual | 18.04 → 14.55 | 45.81 → 38.79 | 2.697 → 0.548% | 1.33 → 1.56 |
| GT 310M | Warehouse | 23,305 → 23,207 | 300.0 → 300.0 | 3/6 | 12.87 → 12.93 | 18.07 → 16.91 | 0.000 → 0.000% | 1.90 → 3.65 |
| GT 310M | Shopping centre | 12,190 → 36,220 | 300.2 → 300.1 | 6/6 | 24.62 → 8.28 | 31.67 → 13.93 | 0.041 → 0.000% | 0.58 → 1.49 |
| GT 310M | Server walk | 11,972 → 14,097 | 147.7 → 149.2 | Manual | 12.33 → 10.58 | 30.59 → 24.37 | 0.134 → 0.028% | 1.21 → 1.59 |

#### Negative averages and controls

* **GMA Solid.** B won two pairs. The average frame took 0.14 ms
  longer, with a median paired difference of 0.06 ms. The entity
  spans rose by 0.036 ms, including 0.021 ms in conversion. The increase
  recurred in all six pairs despite zero input vertices and zero draws.
  Nine mobs were loaded and none were in view. The extra mob pass was
  initialized each frame and queried zero meshes. Frames over 33.33 ms
  increased from 76/13,366 to 124/13,282. Two B windows and one A
  window had p99 above 40 ms. The small fixed cost alone cannot
  explain those spikes.
* **GT 310M warehouse.** B won three pairs. Mean frame time increased
  by 0.055 ms. Entity work fell in every pair, from 6.014 to 4.350 ms
  overall. DX9 finish rose from 1.903 to 3.654 ms. The first A window
  ran at 81.91 FPS and the last at 75.41. The last three pairs differ
  by −0.02% pooled. The table includes all six. Median window p99 of
  successful Present return gaps fell from 16.02 to 15.12 ms. The
  longest gap increased from 23.21 to 31.98 ms. These measurements
  cannot separate driver CPU work, queue backpressure and display
  cadence.
* **GMA static ranges.** On the warehouse view clipping saved 72 of
  8,840 vertices per frame. The static submission timer rose from
  4.472 to 4.588 ms in the isolated comparison, with the same sign in
  4/4 rounds. In the shopping centre clipping saved about 414 of 3,809
  vertices and the same timer fell from 2.761 to 2.708 ms, also in
  4/4 rounds. Whole-frame FPS in the latter probe fell by 0.41%.
  Retest both views with the whole-section containment check.
* **Radeon warehouse.** Six paired wins and improved typical p99.
  There were nine frames above 33.33 ms with B and three with A.
  The longest frame increased from 45.86 to 49.90 ms. Check the
  tail again before treating the higher mean rate as a general gain.

#### Individual changes

Each cell shows the FPS change between B and a variant with one optimization group disabled. A positive number favours keeping it.
Each measured variant ran four times and B ran twice per round.
These ten-second probes are independent of the main FPS table.
Dashes mean the comparison did not run. Effects overlap and cannot
be added. A small change can reflect timing noise or a lack of relevant
work. For example, no eligible mobs were tested in the shopping centre.

| Optimization enabled in B | GMA warehouse | GMA mall | 4570 warehouse | 4570 mall | 310M warehouse | 310M mall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Item templates and visibility | +9.96% | +80.15% | +4.66% | +140.40% | +0.61% | +154.45% |
| Resident item buffers | +1.20% | +18.42% | +0.77% | +39.27% | +0.18% | +31.73% |
| Deferred expansion | +2.34% | +6.01% | +0.49% | +12.65% | +0.19% | +0.90% |
| Wall checks for frames, carts, stands and blocks | +2.38% | +7.83% | +0.44% | +8.97% | +0.27% | +1.72% |
| Shelf visibility behind walls | — | +1.57% | — | +2.45% | — | +0.51% |
| Async checks in motion | — | +4.75% | — | +6.85% | — | +1.45% |
| Mob checks behind walls | −0.48% | +0.01% | +0.04% | +1.72% | −0.23% | −0.07% |
| Shared cart poses | — | +0.80% | — | +2.15% | +0.12% | −0.04% |
| Face reuse and ordered runs | +2.83% | +0.00% | +0.11% | −1.59% | −0.13% | +0.07% |
| Uniform faces | −0.19% | +1.30% | −0.02% | +0.10% | −0.04% | −0.12% |
| Atlas clipping plans | +1.18% | +2.41% | +0.27% | +0.64% | −0.05% | −0.05% |
| Batch storage reuse | +0.58% | +0.90% | −0.13% | +0.90% | +0.07% | +0.01% |
| Compact glint | +0.17% | — | — | — | — | — |
| Direct SWVP draws | +0.67% | +0.20% | — | — | — | — |
| Static range clipping | −0.43% | −0.41% | — | — | — | — |
| Direct SWVP item draws | −0.06% | +4.11% | — | — | — | — |
| Item back-face rejection | −0.17% | +5.66% | — | — | — | — |
| Joining item draws | +0.06% | +0.12% | — | — | — | — |
| Compact item layout | +2.15% | +5.73% | — | — | — | — |

The wall checks on mobs rejected 0.99, 1.42 and 4.48 models per
walking frame on the GMA, Radeon and GeForce respectively. Walking
has no isolated switch control. On the GMA the main warehouse and
mall B windows averaged zero replayed ordinary quads while uniform
faces had 1,033 and about 1,576 hits per frame. A positive replay
probe in that setting is insufficient evidence of a replay benefit.

The follow-up build tests three changes. B skips empty dynamic
passes, starts mob checks with the first eligible mesh and accepts an
entire static mesh when its current projected bounds are fully inside
the frustum. The latter avoids the group loop without reusing an old
camera result. Host checks covered 343,735 material ranges across
different camera positions. All 123,375 fully contained ranges matched
the previous submission. This is a geometry check only.

[Targeted comparison protocol](https://github.com/Mamsikas/horizon-legacy/blob/c37890871cce033a039f84d78e406da49758f7b9/docs/legacy-d3d9.md#entity-regression-recheck)

### Entity regression recheck, 16 December

All 13 captures from [c37890871c](https://github.com/Mamsikas/horizon-legacy/commit/c37890871cce033a039f84d78e406da49758f7b9)
completed normally. All 1,302 regression marks matched the three logs.
Of 401,098 frames, 293,510 belonged to the standing comparisons, 53,624
to the manual routes, 20,097 to driver diagnostics and 33,867 to warm-up.
Each frame had a successful Present. Only the first two groups contribute
to the following comparison. The hardware and settings match 15 December.

P runs the previous candidate (`f002782c3c`). B skips empty dynamic
passes and prepares extra mob checks on demand on both VP paths.
The direct SWVP path also accepts fully visible static sections together.
**A is the 0.1 Entity control except on the GMA warehouse row**, where
it uses B with full static draw ranges. The mall and route compare only
P and B. Compare each row within this capture series. Camera alignment
and server load can differ from 15 December.

FPS is total frames divided by total elapsed time. Entity time covers
preparation and the opaque entity pass, including block entities, and
excludes later translucent draws. Frame p99 and p99.9 use medians of
window percentiles. Wins count faster paired rounds. A route is a
single manual trip per version, including its final partial window.

| GPU | Scene | A FPS | P FPS | B FPS | A → B | P → B | B wins vs P | Entity ms, P → B | Frame p99 ms, P → B |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA 3150 | Warehouse | 18.826 | 18.664 | 18.836 | +0.05% | +0.92% | 11/12 | 12.706 → 12.297 | 59.84 → 58.61 |
| GMA 3150 | Solid terrain | 46.212 | 46.146 | 46.463 | +0.54% | +0.69% | 10/12 | 0.542 → 0.504 | 28.83 → 28.12 |
| GMA 3150 | Shopping centre | — | 11.331 | 11.324 | — | −0.06% | 6/10 | 24.804 → 24.632 | 95.49 → 96.15 |
| GMA 3150 | Server walk | — | 17.975 | 18.215 | — | +1.33% | Manual | 6.772 → 6.458 | 93.81 → 91.52 |
| HD 4570 | Warehouse | 63.053 | 66.867 | 66.893 | +6.09% | +0.04% | 6/12 | 5.464 → 5.494 | 39.45 → 29.06 |
| HD 4570 | Shopping centre | — | 72.722 | 72.853 | — | +0.18% | 6/10 | 5.522 → 5.533 | 21.45 → 21.52 |
| HD 4570 | Server walk | — | 67.765 | 68.474 | — | +1.05% | Manual | 4.984 → 4.942 | 28.80 → 28.69 |
| GT 310M | Warehouse | 79.902 | 78.673 | 78.592 | −1.64% | −0.10% | 7/12 | 4.384 → 4.370 | 14.75 → 14.57 |
| GT 310M | Shopping centre | — | 117.259 | 117.944 | — | +0.58% | 6/10 | 4.294 → 4.291 | 13.20 → 13.07 |
| GT 310M | Server walk | — | 94.832 | 94.798 | — | −0.04% | Manual | 3.614 → 3.590 | 17.94 → 16.84 |

#### Decisions

* **Keep the empty-pass and mob changes.** In the GMA Solid control all
  three variants had nine loaded mobs, none in view and zero dynamic
  vertices or draws. B skipped two conversions per frame, reduced extra
  mob passes from one to zero and saved entity time in 12/12 pairs
  against P. B beat A on FPS in six of twelve rounds. This clears the
  previous fixed overhead. The total FPS difference is inconclusive.
  The few frames over 50 ms remain in the table. The largest recorded
  spans in those B frames were control or renderer work outside Entity.
* **Keep SWVP containment.** In the warehouse both P and B sent 8,768
  of 8,840 static vertices with ten draws. B tested 72 vertices individually
  instead of 8,840. Submission fell from 3.125 to 2.724 ms, faster in
  every round. B matched the full-range control (2.749 ms) and retained
  the edge checks. In the mall the same span fell from 2.458 to 2.295 ms.
* **Recheck the HWVP warehouse.** B won all twelve rounds against A
  on the Radeon. The count over 33.33 ms rose from 4 to 148. Eleven of
  twelve B windows included a frame above 50 ms. In the worst frame of
  each of those windows DX9 finish took 38.35–42.28 ms. P already had
  183 frames over 33.33 ms. The previous day's shorter tail did not repeat.
* **GT 310M.** B won two of twelve rounds against A. It lost 1.98% in
  the first half and 1.30% in the second. Entity time fell by 1.79 ms,
  while DX9 finish rose by 1.94 ms and the whole frame took 0.21 ms
  longer. P and B were close and B had the better typical p99. Neither
  variant had frames over 33.33 ms in the main comparison.
* **Other scenes.** No consistent P to B slowdown appeared in the mall
  or on the routes. GT 310M turning in place gained 2.03%, while turning
  with translation lost 0.84% and won four of ten rounds. These are
  small, mixed differences. The independent walks covered about 687–701
  blocks each as estimated from the ten-second segment endpoints.

#### Frame timing and counts

The finish column includes EndScene and Present. The last two columns
count frames across the entire comparison, with no percentile averaging.

| GPU | Scene | Version | Frames | Seconds | Mean frame, ms | Entity, ms | Finish, ms | p99, ms | p99.9, ms | >33.33 ms | >50 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA 3150 | Warehouse | A | 4,073 | 216.3 | 53.118 | 12.313 | 0.591 | 58.619 | 62.659 | 4,073 | 4,072 |
| GMA 3150 | Warehouse | P | 4,035 | 216.2 | 53.579 | 12.706 | 0.589 | 59.837 | 64.851 | 4,035 | 4,035 |
| GMA 3150 | Warehouse | B | 4,076 | 216.4 | 53.088 | 12.297 | 0.587 | 58.614 | 62.761 | 4,076 | 4,074 |
| GMA 3150 | Solid terrain | A | 9,988 | 216.1 | 21.640 | 0.507 | 0.481 | 28.750 | 48.795 | 72 | 6 |
| GMA 3150 | Solid terrain | P | 9,975 | 216.2 | 21.671 | 0.542 | 0.479 | 28.832 | 44.707 | 60 | 1 |
| GMA 3150 | Solid terrain | B | 10,042 | 216.1 | 21.523 | 0.504 | 0.479 | 28.123 | 52.272 | 35 | 9 |
| GMA 3150 | Shopping centre | P | 3,410 | 300.9 | 88.254 | 24.804 | 0.527 | 95.486 | 97.486 | 3,410 | 3,410 |
| GMA 3150 | Shopping centre | B | 3,406 | 300.8 | 88.307 | 24.632 | 0.529 | 96.150 | 97.276 | 3,406 | 3,406 |
| GMA 3150 | Server walk | P | 2,662 | 148.1 | 55.631 | 6.772 | 0.778 | 93.805 | 100.937 | 2,553 | 1,565 |
| GMA 3150 | Server walk | B | 2,748 | 150.9 | 54.899 | 6.458 | 0.729 | 91.523 | 93.128 | 2,554 | 1,542 |
| HD 4570 | Warehouse | A | 18,921 | 300.1 | 15.860 | 7.928 | 0.780 | 20.803 | 24.500 | 4 | 0 |
| HD 4570 | Warehouse | P | 20,065 | 300.1 | 14.955 | 5.464 | 2.297 | 39.454 | 52.192 | 183 | 89 |
| HD 4570 | Warehouse | B | 20,073 | 300.1 | 14.949 | 5.494 | 2.155 | 29.060 | 52.051 | 148 | 76 |
| HD 4570 | Shopping centre | P | 21,828 | 300.2 | 13.751 | 5.522 | 0.965 | 21.450 | 24.009 | 0 | 0 |
| HD 4570 | Shopping centre | B | 21,867 | 300.2 | 13.726 | 5.533 | 0.968 | 21.525 | 24.277 | 1 | 0 |
| HD 4570 | Server walk | P | 9,839 | 145.2 | 14.757 | 4.984 | 1.330 | 28.795 | 42.251 | 66 | 2 |
| HD 4570 | Server walk | B | 9,914 | 144.8 | 14.604 | 4.942 | 1.360 | 28.692 | 37.931 | 41 | 3 |
| GT 310M | Warehouse | A | 23,977 | 300.1 | 12.515 | 6.163 | 0.994 | 15.186 | 16.968 | 0 | 0 |
| GT 310M | Warehouse | P | 23,607 | 300.1 | 12.711 | 4.384 | 2.892 | 14.751 | 16.316 | 0 | 0 |
| GT 310M | Warehouse | B | 23,584 | 300.1 | 12.724 | 4.370 | 2.930 | 14.566 | 15.847 | 0 | 0 |
| GT 310M | Shopping centre | P | 35,188 | 300.1 | 8.528 | 4.294 | 0.637 | 13.203 | 14.538 | 0 | 0 |
| GT 310M | Shopping centre | B | 35,395 | 300.1 | 8.479 | 4.291 | 0.599 | 13.067 | 14.244 | 0 | 0 |
| GT 310M | Server walk | P | 14,133 | 149.0 | 10.545 | 3.614 | 1.734 | 17.937 | 23.294 | 7 | 4 |
| GT 310M | Server walk | B | 14,328 | 151.1 | 10.549 | 3.590 | 1.789 | 16.843 | 21.775 | 3 | 1 |

#### Weather and HWVP diagnostics

Both main warehouse tests ended at about 1,008 s. Five-second weather
preparation spans, the one-second FPS series and the user's observations
put the Radeon rain at approximately 1,110–1,135 s and the GeForce rain
at 1,060 s through the end. Both were confined to diagnostics. Keep
complete triples only. For the Radeon use dry rounds 1, 2, 5 and 6.
For the GeForce use dry round 1 and report rainy rounds 3–6 separately.
Mixed rounds are excluded here. On the GeForce the one dry triple has
only ten measured seconds per variant.

| GPU | Weather | Arm | FPS | Present, ms | Thread, ms | GPU frame, ms | GPU opaque, ms | Samples | >33.33 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HD 4570 | Dry | A | 62.793 | 0.750 | 0.354 | 14.134 | 0.651 | 154 | 0 |
| HD 4570 | Dry | B | 65.602 | 2.606 | 0.327 | 13.528 | 0.499 | 162 | 82 |
| HD 4570 | Dry | B without resident item buffers | 65.268 | 1.971 | 0.418 | 13.606 | 0.608 | 162 | 61 |
| GT 310M | Dry | A | 78.273 | 1.201 | 0.060 | 11.493 | 0.522 | 48 | 0 |
| GT 310M | Dry | B | 78.281 | 2.965 | 0.139 | 11.462 | 0.450 | 48 | 0 |
| GT 310M | Dry | B without resident item buffers | 78.057 | 2.609 | 0.080 | 11.400 | 0.481 | 48 | 0 |
| GT 310M | Rain | A | 41.211 | 8.541 | 0.047 | 23.416 | 0.561 | 100 | 2 |
| GT 310M | Rain | B | 41.509 | 11.343 | 0.038 | 23.177 | 0.503 | 100 | 0 |
| GT 310M | Rain | B without resident item buffers | 41.311 | 10.871 | 0.075 | 23.159 | 0.549 | 100 | 0 |

Present is wall time inside the actual call. Thread time uses coarse
Windows CPU accounting on the calling thread. EndScene averaged
0.001–0.002 ms. GPU timestamps measure elapsed time in the command
stream and may include idle time. The event was pending immediately
after Present for all dry samples. It was still pending at the next
render for 146/162 Radeon B samples and 48/48 GeForce B samples.
All three GeForce variants recorded the same pending counts. A longer
wait is consistent with queued work, but these data cannot identify a
specific driver cause or measure scan-out. Disabling resident buffers
alone left 61 Radeon frames over 33.33 ms in the dry probes.

[Focused HWVP warehouse protocol](https://github.com/Mamsikas/horizon-legacy/blob/e5aac8e333409ed8e44167a4c9e65274a02787cc/docs/legacy-d3d9.md#hwvp-warehouse-check)

### HWVP warehouse follow-up, 16 December

Both laptops completed all 12 pairs and 12 diagnostic sets in dry weather on [`e5aac8e333`](https://github.com/Mamsikas/horizon-legacy/commit/e5aac8e333409ed8e44167a4c9e65274a02787cc). The primary comparison used 18 seconds per variant per pair with GPU queries disabled. A is the 0.1 Entity path and B is the current candidate. Times read A → B. Frame p99 is the median of window percentiles.

| GPU | A FPS | B FPS | Change | B wins | Entity time, ms | Frame p99, ms | Frames over 33.33 ms | Frames over 50 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HD 4570 | 61.069 | 66.271 | +8.52% | 12/12 | 8.291 → 5.741 | 21.84 → 37.09 | 0/13,197 → 160/14,321 | 0 → 39 |
| GT 310M | 79.944 | 79.871 | −0.09% | 8/12 | 5.342 → 3.958 | 15.06 → 14.72 | 0/17,274 → 0/17,258 | 0 → 0 |

- **GT 310M** showed no consistent throughput loss on this run. The previous −1.64% result did not repeat.
- **HD 4570** was faster on average but less consistent. Its 160 long B frames averaged 48.47 ms, including 35.68 ms in DX9 frame completion. The rest of the frame took at most 33.33 ms in 158 of those frames. The second half contained 139 of the 160 long frames.

#### Warehouse diagnostics and time inside Present

Each diagnostic variant ran 12 times for 10 seconds. C uses 0.1 geometry preparation with the current converter. D keeps the current preparation and restores deferred items through the ordinary converter with resident item buffers disabled. GPU times measure the opaque entity interval, which may include idle time. The extra probes can change frame pacing. The main table above excludes all diagnostic windows.

| GPU | Variant | FPS | Entity time, ms | Present, ms | GPU opaque, ms | Frames over 33.33 ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| HD 4570 | A | 61.077 | 8.287 | 0.633 | 0.731 | 0/7,335 |
| HD 4570 | C | 63.774 | 7.376 | 0.842 | 0.742 | 35/7,660 |
| HD 4570 | D | 65.252 | 6.237 | 1.560 | 0.654 | 168/7,839 |
| HD 4570 | B | 65.841 | 5.718 | 2.095 | 0.594 | 248/7,905 |
| GT 310M | A | 79.682 | 5.321 | 2.720 | 0.469 | 0/9,569 |
| GT 310M | C | 79.765 | 4.988 | 2.962 | 0.471 | 0/9,578 |
| GT 310M | D | 79.548 | 4.222 | 3.831 | 0.429 | 0/9,552 |
| GT 310M | B | 79.771 | 3.897 | 4.190 | 0.400 | 0/9,578 |

In the 248 long Radeon B diagnostic frames, Present averaged 31.82 ms of 44.58 ms. Windows charged about 0.19 ms per call to the calling thread. EndScene averaged 0.002 ms. The stall occurs inside Present and persists with resident buffers disabled. These measurements cannot distinguish GPU queueing, driver scheduling or display timing. They do not measure scan-out.

The two captures accounted for 151,863 frames including warm-up. Both
reported 72 completed blocks with no interruptions and no precipitation.
The GT 310M log matched all 315 test marks. The HD 4570 capture supplied
the complete marks without a separate log. The cameras stayed fixed at
the same warehouse position. The Radeon used a 70° field of view and
the GeForce used 90°. Compare variants within each device.

The extra D3D9 EVENT was still pending at the start of the second
subsequent render in 224 of 446 follow-up polls for Radeon B. None of
those 224 samples was pending at the third poll. For GeForce B all 589
third polls were pending. The GeForce control had 587 pending out of
588 third polls despite having no main frames over 33.33 ms. A pending
poll alone cannot explain the Radeon stalls. No query forced a flush.

#### Investigating DX9 presentation separately

Keep the display investigation independent of the Entity switches.
The release path still presents the windowed swap chain with its previous
settings. The measurements locate the delay inside the API. Its cause
remains open.

1. Reproduce the warehouse view with the same driver, resolution,
   refresh rate, desktop composition state and power settings. Record
   the OS and WDDM versions. On the Radeon warm up for at least nine
   minutes before the trace. The second half of this test had more
   long frames. Also capture a smooth interval for comparison.
2. On a WDDM system use a Windows Performance Toolkit version compatible
   with that Windows installation. Record a short local
   [GPUView trace](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/using-gpuview)
   around the stalls. A 20–30 second trace is a useful start.
   If available, include thread switch stacks and load matching symbols
   in Windows Performance Analyzer. Keep traces private because they
   may include details about other processes.
3. Match CPU calls to D3D9 Present events. Check when the thread stopped
   running, what woke it, which command buffers were queued and executing,
   and whether there was a gap in GPU work. Inspect DWM, flip or blit and
   refresh events where the OS and driver expose them. Distinguish time
   spent waiting from time spent ready to run.
4. Correlate stutters with the presentation timeline. A successful Present
   can return before display. GPU timestamps can include idle intervals.
   Without vendor symbols the trace may identify a driver module and
   waiting stack without exposing its private functions. For a per-draw
   breakdown, instrument DX9 submission separately in a development build
   and compare its overhead against an uninstrumented capture.
