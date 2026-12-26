# Horizon DX9: maintenance and handoff

This fork packages the native Minecraft Java Edition 26.3 client for Windows 7,
with a Direct3D 9 HAL fallback for hardware such as Atom N455 / Intel GMA3150.
Preserve vanilla gameplay, protocol, resources, lighting inputs and player choices.
The DX9 performance work is tracked in TZ 3.

## Repository and upstream

- `main` is the DX9 distribution branch. Develop on `dx9-dev` or a focused branch,
  then open PRs against this repository's `main`, not the official Horizon repository.
- Upstream is `https://github.com/horizon-rust/horizon`. The November 22
  `dx9-dev` integration pins `10b9f3472770ed9307e3d92a509d753f94a03a42`,
  564 commits after the November 18 baseline `df50a07e73`.
  Record the exact upstream revision whenever updating; do not chase a moving head
  during validation. Merge history, never replace it with a force-push.
- The last pre-integration source is `42f0b42d47` in the `dx9-dev` history.
  The old measurements and binaries refer to that revision.
- After an upstream merge, resolve moved code in its new home. Remove redundant
  fork fixes once the equivalent upstream behavior exists. The November integration
  removes duplicate Windows process CPU/RSS sampling in favor of `horizon-system`.
  The system-wide Windows CPU probe remains needed. This sync retains the DX9
  API selection, preparer heap and cancellation controls, and Win7 stack and
  paste support. The lightweight launcher lives on `win7-lite-launcher`.
  The offline encrypted-login
  fix remains separate: an offline profile sends the encryption response and the
  server decides admission; signed-in session authentication is unchanged.
- Keep this document and the fork-specific instructions in `AGENTS.md` current.
  Upstream's other docs describe upstream features, not a promise that DX9 supports
  every GPU pipeline. Do not publish official Horizon releases from this fork.

## Requirements and defaults

- Windows 7 SP1 and a real Direct3D 9 HAL driver. REF/WARP or CPU rasterization
  is not selected. Software *vertex processing* still rasterizes on the GPU.
- The x64 and x86 clients require SSE3. x86 is large-address-aware.
  SSSE3 and newer instructions require runtime dispatch on compatible CPUs.
- The Windows D3D9 runtime is required; an external shader compiler/DXC is not.
  Basic geometry uses FFP with two texture stages. Full environmental/distance fog
  uses embedded PS2 when available, with FFP fallback. Hardware VS2 enables smaller
  vertices but is optional: GMA3150 has no hardware T&L and uses software VP.
- The GPU's shader capability and a historical DX9b runtime are different questions.
  Native XP / historical-runtime compatibility is not established. The owner ran
  x86 on XP with OneCoreAPI, with mouse capture and long-running chunk/crash issues.
  Both packages still use the Win7 ABI and PE subsystem 6.1; do not call them XP builds.
- Prepared legal Horizon resources for Minecraft 26.3 are supplied by the player.
  Never commit or ship Mojang assets, jars, decompiled sources, resources or saves.
- The initial window defaults to 854×480. An explicit size or fullscreen selection
  takes precedence. New DX9 settings default to 32-bit color. The saved 16-bit choice
  requests RGB565 with a checked 32-bit fallback. D24 depth takes priority over that
  request. Textures and alpha remain 32-bit.
- VP Auto/Hardware/Software and Color Depth 16/32 are on the Direct3D 9 tab in
  Graphics. They persist and require restart. A developer environment VP override
  takes precedence. F3 reports effective VP/color, startup logs identify the adapter.
  Graphics API offers Direct3D 9 as an explicit restart choice in the combined build.
- DX9 defaults the Exclusive Fullscreen checkbox to on when the key is
  missing, including automatic fallback to DX9. The initial window stays
  windowed. Existing `exclusiveFullscreen:false` in `options.txt` is respected.
  A window and borderless fullscreen use the additional windowed D3D9
  chain. With both fullscreen options enabled, DX9 alone owns the display
  mode through Reset and the implicit chain. Winit retains the covering
  window and F11 placement. Unsupported modes and monitors on another
  adapter fall back to borderless with a warning. Check the active chain
  in the log. Check F11, Alt+Tab and resolution changes on the actual driver.
- Efficient remains the default. With a user cap in foreground DX9 gameplay,
  a late sleep can trigger a 1 ms WinMM timer request. Release it on loss of
  focus, leaving the capped mode or a second without a wait. Precise remains
  selectable. See the [frame pacing measurements](legacy-d3d9-solid.md#frame-pacing).
- No forced low preset, distance reduction, FPS cap or fixed 128 MiB cap. Advisory
  budgets follow driver/system memory, with bounded paging/fallback under pressure.
  Ordinary tests should remove old HORIZON_D3D9_MESH_MIB/TEXTURE_MIB overrides.
  New upstream guest-capable threads reserve 136 MiB of virtual stack each; this
  is address space, not committed RSS. Keep that distinction in x86 memory reports.

## Ownership and source map

| Area | Files / contract |
| --- | --- |
| Native Windows/D3D9 facade | `crates/horizon-client-d3d9/src/`: COM, pointers, locked memory and Win32 stay here. Device/resources are !Send/!Sync and retain their owner. |
| Backend selection | `horizon-client-render/src/renderer/unified.rs` runs Horizon's device search before opening the DX9 HAL fallback. The active backend owns its resources through the loading screen and world handoff. |
| World renderer | `renderer/legacy.rs`, `legacy/frame.rs`, `legacy/compat.rs`: Frame consumption, lighting, state, unsupported capabilities. |
| Shelf and frame items | `game/blocks/shelf_dx9.rs` and `game/entities/frames.rs` share local model templates within each display context. `legacy/frame/shelf_buffers.rs` submits visible shelf ranges in source order with live fallback. See the [shopping centre measurements](legacy-d3d9-perf.md#dx9-shelf-buffers-and-framed-items-in-the-shopping-centre). |
| Geometry transfer | `legacy/mesh.rs`, `mesh/{convert,upload,arrival,compact,shadows}.rs`, `solid_cache.rs`, `resident.rs`: owned/bounded conversion, immutable arenas, visibility/index plans. |
| CPU geometry and indices | D3D9 `geometry.rs`, `terrain.rs`, `upload_batch.rs`, `shadow_queue.rs` and `terrain/pack.rs` keep exact vertex layouts, lossless shadows and bounded jobs. |
| Terrain visibility | D3D9 `alpha.rs`, `alpha/`, `solid_faces.rs` and `solid_edges.rs` build and query section-local geometry. |
| Display and pacing | `device/fullscreen.rs`, `presentation_formats.rs` and `frame_timer.rs` own native mode changes and WinMM timer lifetime. |
| Textures / HUD | `legacy/atlas.rs`, `frame/gui_cache.rs`; D3D9 `atlas.rs`, `tiles.rs`, `animation.rs`, `screen.rs`, `gui_device.rs`, `texture_levels.rs`. |
| Enchantment glint | `legacy/glint.rs`, D3D9 `glint.rs`, entity/HUD routing in frame code. A masked additive depth-read-only pass only for enchanted geometry; supplied animation UVs and strength/tint are used. |
| Resolution scale | D3D9 `world_size.rs`, `world_target.rs`: persistent native color/depth, hardware StretchRect outside a scene, full-resolution HUD. |
| Embedded shaders | D3D9 `fog*_program.rs`, `terrain_program.rs`; sources and SDK validation in `tools/d3d9/`. No runtime shader compilation. |
| Input/boot compatibility | Win7 clipboard shim; game runtime loading/window setup and HDR stubs keep unsupported DLLs out of imports. Preserve early device choices across loading/title/world handoff. |
| Win7 COM imports | `third_party/windows-link`: only the Win7 target routes classic CoTaskMemAlloc/Free/Realloc through Ole32. Keep combase and other WinRT imports rejected; preserve the narrow patch when updating bindings. |
| Thread stack compatibility | `horizon-guest-stack/src/win7_stack.rs`: VirtualQuery walks the current reservation instead of importing Win8's GetCurrentThreadStackLimits. The upstream stack-size policy is preserved. |
| Shared game logic | Upstream `horizon-client`, `horizon-client-gameplay`, `horizon-gameplay`; do not optimize those as a substitute for improving DX9. Adapt interfaces only as needed for this port. |
| Distribution entry | `tools/build_win7_client.sh` builds `horizon-game` with `win7-wgpu,audio` for the audited Win7 target. The renderer feature includes the native DX9 backend. |

## Rendering and performance invariants

- Reuse Horizon's meshes, normals, tint/AO, lighting, models, CPU entity/particle
  culling and HUD. Sync/Async/Off culling runs before DX9 receives surviving vertices;
  unsupported GPU occlusion is a separate feature. Pending sections are not current
  occluders. Do not bypass conservative readiness checks.
- The DX9 particle draw checks the interpolated position against the same loaded
  view columns as block entities. This includes additive and mod particle groups.
  It runs independently of the optional particle occlusion mode.
- Bulk SectionMesh ownership moves into the existing bounded staging worker. Recycle
  buffers through the mesher's pool off the frame thread, including cancellation.
  Keep epoch/revision guards, job/byte quotas, grouping and nearest-first pressure.
- Edits remain immediately visible. Lossless CPU-shadow compression can run later on
  the same worker: 64 queued keys / 8 MiB plus one active job; pressure falls back
  synchronously. Apply completion only to the identical source Arc. Storage compression
  does not change geometry revisions, native buffers or gameplay responsiveness.
- FFP vertices are 32 bytes; HW VS2 uses exact 20/28-byte layouts when possible.
  Shadows preserve all bits, including signed zero/NaN payloads. Demand uploads and
  compaction assemble encoded bytes directly, avoiding expand/re-encode round trips.
- Native VBs/IBs respect caps and 16-bit indices. Immutable region arenas and cached
  tight index windows avoid needless updates and excessive software transforms.
  Never restore the per-frame reupload or expensive globally sorted-alpha path.
- Basic transparency is intentional. Do not implement improved transparency/OIT by
  multiplying per-frame draws, sorting or uploads on GMA. Correctness fixes must be
  evaluated for cost before being adopted. The ice fix's 23 -> 5 FPS regression was
  rejected; a simpler path recovered about 42 FPS.
- Cache sprite atlas transforms; ordinary UVs avoid polygon clipping, while repeating
  and degenerate UVs keep the general path. Geometry/textures are not reduced in quality.
- GUI uses exact bounded CPU reuse, batched streams, XYZRHW on software VP, and reused
  depth for disjoint inventory models. Keep its fast path for ordinary HUD geometry.
  Glint uses a separate masked path only when present; do not make every widget pay
  for an offscreen enchantment composite. Three-stage FFP squares sampled RGB; on
  two-stage hardware the small glint texture is pre-squared (filtering approximation).
  Keep base/foil state barriers even on one atlas page. Hardware VP reuses the
  existing TEX2 GUI upload for foil; transient foil uploads would invalidate its
  staged serial. SWVP foil uses the separate transient stream, leaving XYZRHW
  ordinary GUI valid. Include glint strength/tint in cached geometry inputs.
- Menu blur applies the six separable box passes after the world and the HUD prefix.
  The foreground uses the same staged geometry and depth surface after native state
  is restored. The two DEFAULT-pool textures take at most 64 MiB combined and are
  freed when the effect ends, on window target replacement and before Reset.
  An unsupported shader, format or allocation leaves the menu drawable and logs
  the failing stage once per device. The GMA3150 RGB565 benchmark used that
  fallback after an invalid-call error. Draws outside a blurred screen use the
  ordinary HUD path.
- Scale 100% has no extra target/resolve. Scaling the world selects its target before
  Clear, then resolves before HUD. Release DEFAULT targets on Reset and when unused.
  No CPU readback is involved. The saved option survives driver/allocation fallback.
- Mip limits use upstream sprite_mipmap_limit, including resampling levels. Native
  texture levels change only on option changes; preserve/refresh current animated
  or frozen frames. Native anisotropy is capped by the driver. RGSS remains a linear
  approximation. Do not silently rewrite unsupported settings or pretend they work.
- Keep normal logs quiet: startup identity/capability and actionable warnings only.
  Dev packages enable periodic renderer diagnostics by default and honor
  `HORIZON_D3D9_LOG_STATS=0/1`. Distribution packages use the ordinary chat
  profiler. On software VP they use ordered entity uploads, stream and
  base-texture state reuse and direct Solid planning. They trim back-facing
  plane bands and off-screen groups conservatively, with a 128-vertex
  threshold for splitting culled gaps. Hardware VP keeps stable Solid
  ranges, the plan cache and reusable index buffers. See the
  [terrain policies and main comparison](legacy-d3d9-solid.md). The
  [performance journal](legacy-d3d9-perf.md) records the GMA measurements.

## Supported scope and explicit gaps

Terrain/cutouts/basic transparency, models and CPU-skinned entities, held/dropped
items, armour, enchantment shimmer, HUD/inventory/chat, particles/weather, overlays,
lightmap, tint/AO, reverse world Z and forward GUI Z are supported. Sky/End effects
are simplified. Verify glint on held items, GUI/inventory models, dropped items and
armour, including alpha masks, occlusion, scrolling, strength zero and custom tint.

The DX9 terrain converter reads the shared vertex's RGB and takes coverage
from the sprite. The fourth terrain byte encodes emission and fluid flags.
Translucent terrain uses a section-local spatial plan, including cross-page
ordering of parallel faces. The shared quad index buffer and blend state stay
the same. Intersecting surfaces can still show ordering errors. See
[translucent geometry](legacy-d3d9-solid.md#translucent-geometry).
Entity overlays 1 and 8 use the upstream hurt
texel and its optional PvP override. Their SM2 programs apply it before the
lightmap and fog and retain the base alpha. A capable three-stage fixed-function
device can apply the tint with the existing fixed-function fog approximation.

Clouds/star field, glowing outlines, shader packs/core shaders, PBR, LOD/BlueMap,
GPU culling/skinning, HDR, MSAA/TAA/FXAA, advanced upscaling, dynamic resolution,
frame generation, offscreen video export, improved transparency, custom CIT glint and split-screen
composition are not implemented. Upstream prepared GPU models fall back to CPU
geometry; new multi-view and native GPU pipeline interfaces are explicitly
unavailable. Empty mod pipeline sets remain valid. Leave unavailable controls visible and disabled
with the API reason, preserving stored values. Do not claim OpenGL/Vulkan parity.

The Win7 archive contains one `horizon-client.exe`. Hardware wgpu uses the
ordinary Horizon API order and renderer. An unsuccessful hardware device search
opens a DX9 HAL device on the same window. Vulkan and DX12 load their runtimes
dynamically. OpenGL uses Win7's system WGL exports and driver entry points.
Win7 OpenGL and Vulkan require suitable native drivers. Standard wgpu DX12
requires a supported newer Windows system. The existing
`HORIZON_GRAPHICS_API=legacy-d3d9` setting explicitly selects DX9.
VP and color choices persist across starts. The Direct3D 9 page appears
while that renderer is active.

## Profiling and TZ 3 baseline

The bounded P0 submission diagnostic and its hardware handoff are recorded in
[legacy-d3d9-perf.md](legacy-d3d9-perf.md). Dev packages log by default; an explicit
`HORIZON_D3D9_LOG_STATS=0` disables them for an overhead comparison.

Use game chat, without --control or a separate binary:

```
/profiler start client
/profiler stop client
```

Send the resulting local .hzperf and latest.log; do not upload automatically. DX9
has no GPU pass timestamps. Draw phases measure wall time, including driver waits;
Windows process CPU/RSS come from upstream probes. A high main-thread execution
percentage can include software VP/driver CPU work. A partly idle Task Manager
chart on the N455's two logical threads does not establish a purely GPU-bound scene.

| Capture (GMA3150) | Duration / frames | FPS (frames / seconds) | Render | Solid | Translucent | GUI | Entity draw / preparation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Nov 15 movement, before 42f0b42d47 | 92.811 s / 3310 | 35.66 | 21.38 ms | 14.68 | 0.99 | 2.84 | little visible entity work |
| Nov 18 movement, 42f0b42d47 | 64.891 s / 2254 | 34.73 | 22.06 ms | 15.55 | 0.72 | 2.73 | little visible entity work |
| Nov 18 server route, 42f0b42d47 | 49.354 s / 557 | 11.29 | 64.11 ms | 35.50 | 3.71 | 2.87 | 16.61 / 5.45 ms |

`profile-20261118-112520Z.hzperf` is movement;
`profile-20261118-113039Z.hzperf` is the server route. Their 5-second process CPU
readings are roughly 1.0–1.5 logical cores on the two-thread N455.

The moving run's upload_queue averages 0.227 ms/frame versus about 0.4 ms earlier;
retained CPU geometry is about 1.7 MiB, native arenas about 9 MiB. The log confirms
background shadow work completes and drains. Overall movement is about 2.6% slower
by frames/time, but the older route was not a fixed paired test: neither a whole-game
regression nor its absence is proved. The server route is a new reproducible baseline,
not a before/after comparison. Its entity cost is real and belongs in TZ 3, together
with terrain submission, software VP, loading spikes and GUI costs. Keep these
captures separate from a new upstream/LTO binary's results.

For every performance claim compare the same source pair, hardware, resolution,
route, distance, settings, warmup and world state. Start with scale 100%, two chunks,
Fog Off and RGB565 on GMA; compare 75/50% separately for pixel-cost sensitivity.
Benchmark loading and steady scenes separately, including p99/slow frames and memory.
A host CPU microbenchmark can validate a kernel, not establish GMA gameplay FPS.

### DX9 client entity counts

A client capture stores `world` snapshots for the active dimension at start and
stop. Read `dims[].entities` and `dims[].block_entities` by registry ID. The
snapshots include off-camera objects. They use the client's existing entity
families, excluding removed mobs, separate player tracking and parked dimensions.
The per-frame health gauge still uses collection lengths.

During capture, `DX9 scene` marks sum roughly one second of frames. Divide by
`frames` for a per-frame average. `loaded_frames` includes invisible frames,
`empty_invisible` is the subset without contents. `bodies`, `items`, `maps`,
`paintings` and `stands` count sources with surviving geometry before atlas
clipping. A frame can supply both a body and contents. These counts do not
measure pixel visibility. `invisible_body_vertices` should always be zero.
`DX9 frame_miss` and `DX9 shelf_miss` group item template misses by
registry ID and reason. A cold template still uses the live draw on its
first frame. `frame_resolved_vertices` and
`shelf_resolved_vertices` count vertices reused after model selection.
These are part of the corresponding item and shelf totals. Buffer
residency is measured independently after the visibility checks.

For each buffer path, `eligible` and `resident` count source vertices,
`uploaded` counts vertices after atlas clipping and `draws` counts actual
submissions from the resident path. Conversion time covers the live opaque
and translucent scans. `vb_ns` includes driver time and filtering. Mixed
live draws and common setup stay shared. Do not add nested timers.

### Shelf and framed item back faces on SWVP

SWVP keeps full-precision CPU copies for direct item submission on eligible
pages. The copies share the resident page lifetime and cost at most 4 MiB
of vertices and 256 KiB of plane descriptors. Upload scratch space doubles
as packing space. Hardware VP and two-sided frame bodies use the original
vertex buffers. A driver refusal or allocation failure keeps the original
buffer path available.

Only eligible single-sided item geometry can lose triangles. Classify both
triangles of each quad after atlas clipping. Only discard the quad when
both agree on an axis-aligned back face and the current projection centre
is safely on its back side. Use the live pose and page origin every frame.
Retain the original order and all vertex attributes. Keep two-sided frame
bodies, special items and the driver's culling state unchanged. Check thin
edges from both sides and while crossing an item's plane on native DX9.

For each `item_` and `shelf_` prefix, `sent`, `direct`, `tested` and
`skipped` count post-atlas vertices in resident runs. `direct` is the
subset of `sent` drawn from user memory. `tested` counts inputs to the
filter and `skipped` only credits savings for accepted output. An empty
result costs no draw. `fallbacks` counts requested direct runs sent
through the original vertex buffer. The `draws` and `vb_ns` counters
cover both paths. `filter_ns` measures selection
and packing inside submission. These CPU times include no GPU timestamps.

### DX9 item stream

Eligible shelf templates keep one quad in the live stream to preserve
order and F3 boundaries. On a miss, the converter replaces this quad
with the complete original template at the saved camera-relative
translation and light. On both VP paths, eligible frames use the same scheme for bodies and items.

On SWVP, consecutive compatible direct draws share a submission even if the
source storage has gaps. Keep the original order, texture, world
transform and material. Live draws break groups. Limit the unfiltered
input to the smaller of the adapter limit and 512 KiB. A rejected call
replays every original range through its resident buffer.

The `shelf_vertices`, `shelf_eligible` and `shelf_resident` counters still
refer to full models. `shelf_deferred` counts original vertices omitted
from the initial stream, excluding the retained four per item.
`shelf_restored` counts the subset that needed live expansion. The
`shelf_joined` and `item_joined` counters count additional ranges in
successful direct groups. A fully filtered range can be in a group, so
use `draws` for the actual call count and check `sent`, `skipped` and
`fallbacks` alongside frame times. HWVP keeps its original buffer path.

### DX9 frame copies

Frame occlusion runs whenever the original decision asks for it.
Store each oriented template's exact local
extrema and add the live translation in f32. Passing the resulting pair
to the ordinary mesh query preserves the f64 camera addition and 0.05
block margin in both synchronous and asynchronous mode. Do not use the
async camera-bounds overload here. Keep full copies for unbounded or
ineligible templates, shadow casters and ray layers. Invisible frames
still omit their bodies. Maps keep their separate path.

The `body_` and `item_` counts refer to full geometry after visibility.
`deferred` counts omitted vertices, `restored` counts how many required
expansion, and `bounds_queries` counts mesh checks with the two extrema
before visibility rejection.

During capture, `carts`, `cart_vertices`, `eg_minecarts` and `cart_convert_ns`
separate minecart model count, geometry, preparation and conversion.
`live_block_vertices` and `live_block_convert_ns` cover block models
emitted into the dynamic stream before breaking overlays. The existing
`eg_block_entities` lap includes more than just those live vertices.

### DX9 minecarts and uniform faces

On both VP paths, prepare a display block once per
resolved state in the current cart pass. Its seed, default tint, terrain
shade and atlas coordinates are common. Transform the original local positions with each cart's
matrix and use its own light. The same kind can share its initial body
pose. Preserve display offsets, rail motion, jitter, damage animation,
chest rendering, TNT effects and both visibility tests. Limit retained
display arrays to eight states and 128 KiB in total. On overflow the
original builder still renders the model.

The DX9 converter groups ordinary opaque faces with a uniform normal,
colour and light at all four corners. The two-way table checks the bits of all four
UV pairs and validates the current atlas tile before reuse. A different
light only updates the lightmap coordinates. Changes to colour, normals
or dimension lighting refresh the diffuse colour. Positions are live.
The regular atlas code places tiles and clips seams. A run stops at
state, page, overlay and geometry boundaries. Nonuniform faces keep
the existing converter. Hardware timing is pending for HWVP.

Measure preparation with `eg_minecarts` and conversion with `cart_convert_ns`,
`stand_convert_ns` and `live_block_convert_ns` in the DX9 scene markers.
The conversion times are included in `d3d9_dynamic_entity_convert`.

* `cart_shared_vertices` counts repeated display vertices prepared from
  an earlier model in the same pass. `cart_shared_poses` counts repeated
  body poses. These precede final mesh occlusion. Check `carts` and
  `cart_vertices` for the surviving models.
* `flat_quads` includes misses. `flat_hits` counts whole faces using a
  validated physical mapping. Subtract hits to find the fallback count,
  including split polygons. The `cart_flat_hits`, `stand_flat_hits` and
  `live_block_flat_hits` counters attribute hits to their source.

### SWVP resident item layout

On SWVP with direct draws, resident shelf and framed item textures
can use the existing 2048² entity page, subject to the same device caps,
texture budget, per-frame upload limit, padding and seam rules. Page pressure from
resident items can trigger the allocation. In that case live geometry
keeps its original atlas until it reaches its own activation threshold.
Capacity misses use main pages. Pin each referenced buffer's compact
tiles before placing more. Evict a buffer whose tiles have been recycled.
A compact upload failure rebuilds delayed geometry on the main atlas
before submission. Check for texture changes on turning away and back,
replacing items and resetting the device.

New buffers reuse a nearby origin when the first slot of a new buffer
is within 16 blocks of it on all axes. Otherwise they start a group at
the nearest section boundary. Full-precision vertices are written once
in that local coordinate system. Draws still require an identical world
transform, material and texture, in original order. Different origins
can change the conservative margin of the item back-face test. Compare
`tested`, `skipped` and `sent` as well as the draw counts.

* For `shelf_` and `item_`, `packets` counts groups separated by source
  boundaries, `texture_breaks` and `origin_breaks` count internal direct
  batch boundaries. Subtract `both_breaks` once for their union. Fully
  filtered runs can still form boundaries. Use `draws` for driver calls.
* `compact` per source counts accepted direct vertices on the compact
  page. `cross_page` counts transitions between different geometry buffers
  inside successful direct batches. `shared_origin_vertices` counts
  resident source vertices on pages reusing another page's origin.
* `compact_available` counts frames with a compact layout at buffer
  preparation. `stale_pages` counts discarded geometry buffers and
  `layout_fallbacks` counts full resident replays on compact upload failure.
  Compare the combined submission timer, per-source VB times and actual
  frame times. The sub-timers overlap.

### Static block entity ranges on SWVP

On devices with direct SWVP draws, bound groups of 24 post-atlas
vertices using remaining section cache space. For sections with at least
eight groups, accept the entire mesh when its tight bounds lie fully
inside the current frustum. Otherwise test individual groups against the current
frustum and translation with a 1/32 block margin. Trim hidden ends,
bridge interior gaps below 144 vertices and preserve material order.
Missing metadata, uncertain geometry and HWVP retain full ranges.
Inspect chests and banner poles at the screen edges and across a section
boundary, including opening a chest and resetting the device.

In a capture, `static_sections` and `static_models` describe selected
source sections and models, including `static_fallback_sections`.
For resident ranges compare `static_input` with `static_sent + static_skipped`,
`static_tested` with input and `static_draws` with `static_ranges`.
These are CPU counts and submitted vertices. The GPU can still hide
pixels in the depth test. See the [mall trials](legacy-d3d9-perf.md#mall-visibility-swvp-14-december).

### What the DX9 entity path owns

* Horizon prepares the world, animation, model poses, draw distance,
  frustum and ordinary Sync or Async decisions. The shared algorithms
  live in `horizon-client-gameplay/src/{entity_occlusion,occlusion_culling}.rs`.
  At upstream [1fe1560c28](https://github.com/horizon-rust/horizon/blob/1fe1560c288b7079fba168b0f5bb22f5ee3d4e90/crates/horizon-client-gameplay/src/entity_occlusion.rs#L225-L242)
  all three Async query sites still skip translation. The worker still
  [compares the exact eye position](https://github.com/horizon-rust/horizon/blob/1fe1560c288b7079fba168b0f5bb22f5ee3d4e90/crates/horizon-client-gameplay/src/occlusion_culling.rs#L905-L918).
  Recheck those conditions at the next sync.
* In `horizon-client/src/game.rs` the fork hooks into Horizon's CPU
  preparation. `game/blocks/shelf_dx9`, the entity builders and the
  DX9 timing hooks can reduce work before a vertex reaches the backend.
  Guard these additions by Windows DX9 support and the active renderer.
  Leave the common worker and the wgpu drawing path alone.
* `horizon-client-render/src/renderer/unified.rs` dispatches to the
  active backend. The DX9 implementation in `renderer/legacy/` converts
  to physical atlas coordinates, groups draws and owns resident buffers.
  `horizon-client-d3d9/src/device.rs` selects the VP mode, manages
  the device and sends the actual draw calls.
* HWVP performs vertex processing on the GPU. SWVP does it on the CPU.
  Both rasterize on the GPU. Deferred expansion, shared cart poses,
  face mapping and wall checks run before submission. Keep direct
  user-memory draws, their item layout and the CPU selection of
  individual back faces and static vertex ranges specific to SWVP.
  Splitting a resident buffer to avoid GPU work can cost more driver
  calls than it saves on HWVP.

### Walls and shelves on DX9

With vanilla models, test eligible shelf items against walls in both
Sync and Async. Check emitted geometry of special items against the
frustum. In Async, test surviving frame bodies, framed items and carts
at a fixed eye. When the camera changes position, the motion switch
enables checks of those groups, armour stands and eligible dynamic
block models. A worker's pending result alone can never hide a model.
Keep glowing outlines, ray layers and shadow casters on their original
paths. Off bypasses the extra checks. If the Async worker failed to
start, Horizon falls back to Sync and the extra Async checks stay off.

Graphics → Direct3D 9 → Async Entity Culling in Motion is on by default.
The setting applies immediately on both VP paths and persists as
`d3d9AsyncMotionCulling` in `horizon-graphics.txt`. It leaves the global
Entity Culling mode and preset unchanged. The control requires an active
DX9 device, Async and the default models. Shelf, fixed-eye and ordinary
frustum checks are independent of the switch.

**Mob Culling Behind Walls** controls only the extra DX9 check on
completed living models in Async. It defaults to on and saves as
`d3d9AsyncMobCulling`. At a fixed eye only this switch is needed.
During translation both it and **Async Entity Culling in Motion** must
be on. Disabling the mob option leaves frames, carts, stands, shelves,
ordinary Horizon culling and other block models unchanged. Both
switches take effect immediately on SWVP and HWVP. Neither changes
Sync, Off or the graphics preset.

The mob pass uses the current frame's fully posed CPU mesh. Outlines,
beams, GPU skinning and unsupported custom rendering stay on their
existing paths. Each pass starts fresh. After unsuccessful tests, check
the next model, then one in 2, 4, 8 and at most 16. A confirmed wall
restores full checks immediately. An untested model keeps its ordinary
visibility path. Compare `mob_wall_queries`, `mob_wall_skipped`,
`mob_wall_hidden`, `mob_stock_hidden` and `mob_sent`. The 4,096-probe
budget is separate. The conservative projection skips cells near the
eye because using them as occluders could hide visible geometry.

Horizon ties a worker's hidden answer to the exact camera position
([8f5ba77ab3](https://github.com/horizon-rust/horizon/commit/8f5ba77ab3417fda211a591fdaef61283382cdb7)).
It skips requests during translation because the next frame would
usually discard them ([d87992bdf3](https://github.com/horizon-rust/horizon/commit/d87992bdf3937e530c8b870133cd9408b0ae9c68)).
Turning at a fixed position still allows reuse. Frustum, distance and
eligible section tests are separate. The extra DX9 checks run on the
render thread and use the current eye, including bob. They never
consume a previous frame's visibility result.

Each pass starts with an empty 4 KiB direct-mapped block cache and its
own lookup budget. The test visits the centre ray to skip open planes.
Only a complete cross-section of ready full opaque blocks covering the
entire padded model can prove occlusion. Unknown data, openings,
pending edits or uploads, unsupported poses and exhausted budgets
keep the draw. Inspect doors, screen edges,
swapped items, banners, light changes and wall edits in motion.

* `shelf_wall_probes` and `moving_wall_probes` include cache hits.
  `lookups` counts calls to the readiness check. `exhausted` counts
  passes that reached the budget. The shelf and block passes each have
  4,096 probes, frames 3,072, carts and stands 1,024 each.
* Add `shelf_view_vertices` and `shelf_wall_vertices` to the surviving
  `shelf_vertices` for the original work. The view count covers special
  items discarded after emission. `moving_vertices` covers source mesh
  vertices saved in frames, carts and stands. `moving_blocks` counts
  additional positive block queries before model emission. Historical
  `moving_*` counters include fixed-eye frame and cart checks. Ordinary
  block queries and positive answers remain separate.
* Compare `async_same_position` with `async_worker_frames`. Sum
  `moving_bodies`, `moving_items`, `moving_stands`, `moving_carts` and
  `moving_blocks` to cross-check `moving_wall_hidden`. Counts are CPU
  work, independent of pixels rejected by the GPU.

See the [GMA3150 measurements and the terrain breakdown](legacy-d3d9-perf.md#swvp-wall-checks-14-december).

### Entity release checks

Use the standard client profiler above. Entity counts and timing marks
are collected during a capture. F3 separates entities and block entities,
and charges shared submission time once. All rows compete for the same
eight positions in the timing list.

The distribution uses the optimized Entity path on both VP modes. The
comparison commands, 0.1 control path, test camera and temporary GPU
queries were removed. The build uses the same feature selection as
`main`. The two user settings still apply immediately in Async mode.

For an in-game smoke test, check the following on both VP paths.

- Review the warehouse, a dense shop and a clear view with F3. Verify the
  sorting and totals after turning away from all visible entities.
- Inspect boats on water, patterned banners placed and in hand, villager
  arms, invisible frames with items, maps, moving lids and minecart poses.
- Move past doors, wall edges, shelves and armour stands. Check opening
  and closing a wall, visible outlines, beams, item swaps, model reloads
  and lighting changes. Toggle each Async option separately.
- Check steady frame times and long frames as well as average FPS. The
  [HWVP follow-up](legacy-d3d9-perf.md#hwvp-warehouse-follow-up-16-december)
  records the Radeon presentation stalls and a separate Windows trace plan.

For the original comparisons see the
[0.1 benchmark](legacy-d3d9-perf.md#entity-regression-suite-15-december)
and [regression recheck](legacy-d3d9-perf.md#entity-regression-recheck-16-december).
The paired hardware measurements used the identified test revisions.

### DX9 close-up mob trial

On the GMA3150 the original 23 December capture fell from 58.55 to 22.89
and recovered to 59.63 FPS with one submitted mob and 960 source vertices
per frame. Its presentation span included the final EndScene.

The 25 December manual runs used `38b1945781`, SWVP, 1024×600 RGB565,
exclusive immediate presentation, point filtering and two chunks. A drew
the original model and B skipped faces with a fully transparent texture
footprint. All 7,292 frames were presented. The same mob was present
through each run. These are the stable portions of the close views, using
the common interval from second 10 to second 19. Area is the sum of
projected quad areas in units of the world render target, before depth and
alpha tests. It counts overlapping surfaces.

| Model | Arm | Blocks | Source → submitted faces | Area before → after | FPS | Present ms | CPU in Present ms |
|---|---|---:|---:|---:|---:|---:|---:|
| Villager | A | 0.986 | 240 → 240 | 5.55 → 5.55 | 31.8 | 19.2 | 0.3 |
| Villager | B | 0.682 | 240 → 116 | 11.35 → 4.61 | 35.4 | 15.7 | 0.6 |
| Cow | A | 0.991 | 60 → 60 | 1.78 → 1.78 | 58.0 | 6.5 | 0.3 |
| Cow | B | 1.108 | 60 → 60 | 1.33 → 1.33 | 64.9 | 3.5 | 0.6 |

The different distances preclude a direct speedup estimate. EndScene
averaged under 0.01 ms. Each close view used a single dynamic draw.
For a villager at 3.443 blocks, A and B averaged 81.2 and 80.3 FPS
respectively (seconds 23–29 of A and 1–4 of B). In B the alpha check
cost about 0.21 ms there. Results from one villager do not quantify
village throughput.

A descriptive fit across the four captures gives about 3.7 ms more
frame time per additional screen of submitted area. This uses 87
one-second bins, excluding the first and last full seconds and bins
where sampled area varied by more than 0.2 screens. These repeated
observations of a few views point to pixel cost but cannot establish
hardware execution time or identify a driver wait.

#### Fixed-view results on 26 December

Build `0a2efff3aa` on GMA3150, SWVP, 1024×600 RGB565, point filtering,
fog disabled, immediate presentation. Each row is a separate fixed view.
The source geometry, horizontal distance to the nearest mob and sampled
input area were constant within each recording. All 8,874 frames were
presented. FPS below is 1000 divided by the median of four steady
window means in milliseconds, omitting the first 300 ms of each
1.5-second window and the separate five-second queue diagnostic.

| Nearest mob | Mobs | Projected screens | A | B | C | D | E |
|---|---:|---:|---:|---:|---:|---:|---:|
| Villager 0.677 | 1 | 9.436 | 19.95 | 33.54 | 37.28 | 52.34 | 56.77 |
| Villager 3.461 | 2 | 0.491 | 81.14 | 83.18 | 82.88 | 81.93 | 82.62 |
| Cow 0.958 | 1 | 1.044 | 59.95 | 60.27 | 70.80 | 69.05 | 70.59 |
| Villager 2.544 | 2 | 0.035 | 68.20 | 67.89 | 68.25 | 67.27 | 66.87 |

In the first view E removed 124 of 240 quads, reducing projected area
from 5,797,222 to 2,731,165 pixels before depth and alpha tests. A and E
each used one dynamic draw. Mean Present fell from 36.25 to 4.97 ms
while CPU inside Present averaged 0.33 and 0.46 ms. This is consistent
with pressure on pixel processing and the presentation queue. The first
event failed during the prior-work drain in that view. Its status did
not distinguish a 120 ms timeout from a driver error, so this capture
cannot supply an isolated GPU duration. The other three captures
completed 15 event sequences each.

The cow had no empty faces. In the last view the 124 empty faces saved
zero projected pixels. E still spent 0.17 ms in the filter versus 0.06
ms for C. One slow E window affected this comparison. The small
differences need a repeat before drawing conclusions about small models.

#### Follow-up on 26 December

Build `847ade2c86` used the same GMA3150 setup and a frozen world.
Each capture held one model, distance and sampled input projection
constant. All 9,702 frames and 48 event sequences completed. The FPS
statistic is the same as above with four two-second windows per arm.
The last two columns show the median dynamic pass duration plus event
tail less the empty control, with three isolated sequences per arm.
These include driver costs and the other dynamic objects in that draw list.

| Model | Blocks | A | C | E | F | A ms | F ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| Villager | 0.843 | 25.64 | 44.87 | 67.50 | 67.14 | 31.24 | 5.86 |
| Cow | 0.964 | 54.04 | 67.06 | 69.38 | 68.52 | 8.61 | 3.47 |
| Villager | 4.450 | 82.71 | 83.36 | 86.09 | 82.94 | 2.13 | 1.23 |
| Cow | 5.178 | 72.79 | 71.90 | 72.03 | 71.32 | 0.96 | 0.91 |

F declined the alpha checks on both distant models. E still removed
124 of 240 villager faces there. For the cow E checked 60 faces and
removed none. The cow views also contained 240 live block vertices.
The dynamic pass took one draw in A and two in C, E and F. The small
FPS deficit in the distant cow view needs a follow-up with shared
layouts and preserved batching. No real-route conclusion follows
from these fixed views.

#### Shared layout and draw comparison on 26 December

Build `a299af3fe1`, GMA3150 SWVP, Chell 1.8b, 1024×600 RGB565,
point filtering, immediate presentation, two chunks, fog disabled.
All 13,265 frames were presented and all 75 isolated event sequences
completed. Each 45-second capture alternated A/E/F/G/H for 40 seconds.
The FPS statistic uses the median of four steady window means in ms
converted to FPS, excluding the first 300 ms of each two-second
window and all five seconds of queue diagnostics.

| Arm | Rendering path |
|---|---|
| A | Original full mob shader |
| B | Skip proven empty faces, caching the alpha classification |
| C | Use the equivalent unfogged shader when both fog contributions are zero |
| D | B and C together |
| E | D plus opaque writes for proven binary samples, keeping alpha testing |
| F | Select the extra alpha checks per model, keeping C's fog proof |
| G | Share the alpha classification of ordered groups of faces |
| H | G plus preserve compatible batches across shader and blend changes |

| View | A | E | F | G | H |
|---|---:|---:|---:|---:|---:|
| Villager 0.689 blocks | 17.36 | 57.66 | 57.34 | 57.53 | 53.25 |
| Cow 0.882 blocks | 50.65 | 68.37 | 68.40 | 68.76 | 60.37 |
| Villager 4.974 blocks | 74.58 | 76.09 | 75.19 | 76.14 | 76.11 |
| Cow 5.857 blocks plus a panda | 87.28 | 86.81 | 88.97 | 89.00 | 88.26 |
| Pen, 46 moving cows | 24.36 | 24.45 | 24.65 | 24.58 | 24.41 |

In the first view G removed 124 of 240 villager faces, reducing
projected area from 6,411,205 to 2,611,808 pixels. Mean Present fell
from 41.29 to 2.78 ms. Across seconds 10–16 several CPU stages slowed
down together in H, G and F. G's four windows were 57.3, 39.9, 57.8
and 57.7 FPS. Pooling all G steady frames gives 53.18 FPS. No
individual window was discarded.

Keep G as the candidate. E and G sent the same vertex and draw counts in
these scenes. G reduced the median window cost of the villager
filter from 145 to 79 microseconds in the close view and from 140
to 74 in the distant view. F missed the distant villager savings.
H joined a mob to 240 live block vertices in both close views.
The shared draw had to allow alpha blending again. One draw cost
more frame time than two. The fourth view did not reproduce the
previous distant cow and live block combination.

In the pen G hit all 20,148 layout lookups over its 219 frames, reusing
604,440 face results. The cache was already warm during ordinary play.
No cow faces were entirely transparent. The source area in this view was
unavailable because v4 capped projection at 2,048 quads. Pooling
steady frames gives 24.36 FPS for A and 24.34 for G. Stock A spent
0.459 ms per frame counting eligible faces. The mean G filter plus
dynamic pass cost 5.653 ms versus 5.634 ms for A's dynamic pass
alone. The earlier pen comparison does not establish a gain or
rule out a small regression. The v5 control removes the A scan.

#### Pen control and thin model parts

Build `ebc9a80f7b` recorded all 3,130 frames on the same GMA3150.
In the twelve paired windows A averaged 25.79 FPS and G 25.53.
The last pair included a system CPU spike and simultaneous slowdowns
in terrain, GUI and ticks. Excluding that whole pair gives 25.80 and
25.83 FPS. The pen showed no clear throughput change.

With only the 46 cows, G used one dynamic draw. In all 55 steady G
frames with one additional salmon, the pass used 20 draws. Of the
48 additional faces 20 had unknown alpha. The old footprint check
rejected a constant U or V, splitting the five flat fins between
blended and unblended runs and preventing reuse of both layout blocks.
Replaying this pattern with synthetic single-page geometry produced
20 state runs for one fish and 920 for 46 consecutive fish. The new
path produces one run in both cases. These are CPU checks of the
planned runs. Verify actual draws and frame times on hardware.

#### Stock and shared control

Run `/profiler start client mob_compare` for 122 seconds with a fixed
camera. Use the moving herd to check throughput. Preserve settings
and leave the FPS limit above the measured rate. Manual `mob_a` and
`mob_g` commands run until `/profiler stop` without blocking queries.
Ordinary play on this test branch uses G on SWVP and HWVP.

G has no screen size threshold. It splits the existing entity spans into groups of up to 32 quads, using one bit per face. The two-way
cache has 64 sets. An index suggests candidates and a hit requires
the exact UV bits of all corners and the same eligible faces. Reuse
survives movement and changes to lighting, pose and vertex tint.
Every draw checks live vertex alpha, texture filtering and both fog
curves. Each cached entry tracks the original atlas tiles of its padded
footprints. A patch to any of those tiles forces a fresh classification.
Replacing the atlas releases its cache. Unknown results use the ordinary
alpha path and incomplete groups are left uncached.

Constant U or V uses the same padded atlas footprint, including both
sides of a tile boundary. UV width alone never proves that geometry
is invisible. G disables blending only if every retained ordinary face
of the model permits it. A fractional sample, unknown footprint or
faded vertex keeps blending for that model's ordinary faces, including
earlier blocks. Empty-face removal and fog selection remain independent.
This preserves the original order and alpha test. Distinct pages,
overlays and fog states can still require separate draws.

G uses each model's bounds and the terrain shader's conservative
margin to prove both fog contributions inactive. The bounds reduction
now uses packed float min/max and rejects non-finite positions. If a
fog curve may contribute or the shader is unavailable, the original fog
program remains active. Check water, blindness and distance fog.
The batch merging experiment and the projected size threshold are removed.

The first 120 seconds repeat AGGA GAAG three times. Each arm gets
twelve five-second windows. Compare shown frames with `steady=1`,
starting 400 ms into each window. The last two seconds isolate the
queue, first G then A, with up to three event sequences per arm.
Expect possible brief stalls in this tail. Exclude it from FPS.

The `.hzperf` file contains `DX9 mob start`, `frames` and `stop` marks.
Version 5 lists all columns in the start mark. Frame rows are
comma-separated with a semicolon terminator. Arm IDs remain 0 (A)
and 6 (G). The stop mark maps one-based nearest mob IDs to registry
names. `submitted` counts submissions by registry ID across recorded
frames, in dictionary order. Zero is the unknown ID, counted separately
in `submitted_other`. Distance is horizontal from the camera in
thousandths of a block.

- `input` counts source quads. A bypasses the eligibility scan, so its
  `eligible=0` means unmeasured. In G, `eligible` counts ordinary
  supported faces, `checked` counts individual texture lookups and
  `reused` counts those avoided. `layouts` and `layout_hits` count
  requested and reused groups. `unknown` keeps the normal alpha path.
  `skipped` requires a clear padded footprint. `unfogged` and
  `no_blend` count retained faces using each specialization.
  Fog starts are raw f32 bits. `fog_available` checks both shader objects.
- Only the diagnostic tail requests projection, up to 8,192 source
  quads. Where `projected=1`, `in_px`, `skip_px`, `plain_px` and
  `binary_px` sum clipped source, skipped, unfogged and unblended
  face areas. The last two may overlap. A zero without projection
  provides no area measurement.
- `dynamic_us` and draw counts cover the shared dynamic pass. Filter
  and projection timers precede that pass. `encode_us` includes them.
- `present_us` measures swap-chain Present separately from `end_scene_us`.
  Average `present_cpu_us` over many frames because thread CPU accounting
  is coarse. An unavailable reading is encoded as `u64::MAX`.
- For `fence_status=5`, `prior_us` drains preceding work, `empty_us`
  measures an empty event and `tail_us` waits after dynamic submission.
  Compare the sum of dynamic submission and tail against the empty
  control. These intervals include driver, scheduling and query costs.
  Status 0 means no attempt, 1 unavailable, and 2, 3 or 4 an incomplete
  prior, empty or tail event. API errors stop probing. Status 12, 13 or
  14 indicates expiration of the shared 240 ms polling deadline at that
  stage. Record the elapsed wait and skip further events for that arm
  only. Ordinary play and timed windows do not issue these events.

## Build, CI and validation

`tools/build_win7_client.sh` pins nightly-2026-11-11, uses rust-src/build-std and the
Win7 GNU target, static native support and the portable CPU flags above. Install
its pinned cross tools with tools/bootstrap_win7_cross.sh. Set WIN7_ARCH=x86 for
32 bit; default x64. An early COM-only import probe runs before the full game build and is never shipped.
The optimized legacy profile uses Thin LTO, one codegen unit,
opt-level 3, panic=abort and stripped debug info. Keep linker memory bounded through
build parallelism; do not turn LTO off silently. Benchmark its effect honestly.

Actions keeps DX9 Win7 package/audit/tests, SDK shader validation and real x64/x86
Windows tests comparing the Win7 stack query with the modern API. Upstream
release/site/launcher/telemetry/mod publishing bots are not this fork's CI. Future
merges must not reactivate them accidentally. The downloadable x86 and x64 client
artifacts are intentionally one-file ZIPs containing only `horizon-client.exe`.
The build still creates and checks `TESTING.txt`, `build-info.txt`,
`SHA256SUMS` and the architecture's strict PE import report in its private
workspace; those audit files are not shipped beside the executable. No inner ZIP,
smoke EXE, horizon-ctl, assets or saves is uploaded. Artifact retention is finite.

Validation must cover CPU geometry/queue/index/mask contracts, Win7 architecture,
subsystem and static/delay imports, Windows DX9 compilation and SDK shader checks.
Never solve an import rejection by allowing an unavailable Win8/10 API. A successful
build does not verify rendering on GMA. Record actual hardware checks separately.
