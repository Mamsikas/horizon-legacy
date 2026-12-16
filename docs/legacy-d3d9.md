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
| CPU geometry and indices | D3D9 `geometry.rs`, `terrain.rs`, `upload_batch.rs`, `texture_pages.rs`, `shadow_queue.rs`: lossless shadows, original encoded layouts and bounded jobs. |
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
  base-texture state reuse and the Fine solid plan. It refines conservative
  coarse bounds with smaller groups within the 128-box section budget and
  splits draws at culled gaps of at least 512 vertices. The
  [performance journal](legacy-d3d9-perf.md) records the GMA measurements.

## Supported scope and explicit gaps

Terrain/cutouts/basic transparency, models and CPU-skinned entities, held/dropped
items, armour, enchantment shimmer, HUD/inventory/chat, particles/weather, overlays,
lightmap, tint/AO, reverse world Z and forward GUI Z are supported. Sky/End effects
are simplified. Verify glint on held items, GUI/inventory models, dropped items and
armour, including alpha masks, occlusion, scrolling, strength zero and custom tint.

The DX9 terrain converter reads the shared vertex's RGB and takes coverage
from the sprite. The fourth terrain byte encodes emission and fluid flags.
Basic transparency draws the inset of the standard honey block before its
shell when their layers share a texture page. Honey assets on separate pages
use the existing page order. Entity overlays 1 and 8 use the upstream hurt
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
budget is separate. `mob_near_skips` counts near cell centres passed
over by the conservative projection. They can include air.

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

### HWVP warehouse check

The [16 December recheck](legacy-d3d9-perf.md#entity-regression-recheck-16-december)
left two open questions in the warehouse. Rerun only this scene, once
on the HD 4570 and once on the GT 310M, using the Windows 7 test build
of this PR.

1. Use the same spot and first-person view looking at the chests.
   Keep the default pack, 1366×768, nine chunks, uncapped FPS, VSync
   off and Asynchronous Entity Culling with both DX9 switches on.
   Wait for loading and camera motion to settle. Start in clear weather.
2. Run `/profiler start client warehouse_hw`. Stay still. The test locks
   the view, alternates variants and stops after about 17 min 36 s.
   If it rains, clear it as usual if possible and let the test finish.
   The test never changes weather, render quality or saved settings.
3. Save the original `.hzperf` and the matching log for each machine.
   Keep the two device names distinct. No manual stop or extra run of
   the old commands is needed.

Each of 12 rounds starts with an A/B pair without GPU queries, with
2 s warm-up and 18 s measured per variant. A runs the 0.1 Entity path,
B runs the current candidate. The order reverses in half the rounds.
Each pair is followed by four diagnostic windows, each with 2 s warm-up
and 10 s measured. Every variant occupies every position three times.
Only the diagnostic windows enable GPU queries and time individual
EndScene and Present calls.

| Diagnostic | Entity preparation | DX9 conversion and submission |
| --- | --- | --- |
| A, `Reference` | 0.1 | 0.1 |
| C, `ConvertOnly` | 0.1, full geometry | Current |
| D, `NoResident` | Current | Current, with deferred items restored through the normal conversion path |
| B, `Full` | Current | Current, including resident item buffers |

Compare A with C to hold the input path fixed and B with D to isolate
resident buffers. C versus D also includes the work of restoring deferred
items. Check object counts and input vertices when comparing these windows.
The server and moving mobs can change during a capture.

- `wet_frames` counts frames with nonzero precipitation intensity or
  weather geometry. `weather_vertices` counts generated vertices. Any wet
  frame, including warm-up, excludes the whole pair or the whole quartet
  from dry comparisons. The two sets are assessed independently. Keep
  all raw windows and use the `DX9 warehouse` marks with `dry=true`.
  The final A/B totals include only complete dry pairs. Zero pairs means
  no result. The duration stays fixed.
- `slow_*` sums cover frames over 33.33 ms. Divide frame, CPU and entity
  nanoseconds by `gt_30hz`. Use the corresponding sample counts for
  finish spans, Present calls and thread CPU time. Missing samples carry
  no timing information. `slow_without_finish_under_33` counts frames
  whose remainder after subtracting the DX9 finish span fits the budget.
  This is an accounting check. Removing a wait could move it elsewhere.
- A sampled EVENT still pending after Present is checked at the start of
  up to three subsequent renders, stopping when ready. Use
  `event_later / event_poll1`, `event_pending2 / event_poll2` and
  `event_pending3 / event_poll3` as conditional fractions. Warm-up discards
  previous results. No query forces a flush or waits for completion.
  These observations cannot determine the exact queue depth or screen
  refresh cadence.

### Entity regression recheck

Keep the first-person view, resolution, pack, draw distance and power
settings from the [December benchmark](legacy-d3d9-perf.md#entity-regression-suite-15-december).
Use uncapped FPS, VSync off, Asynchronous Entity Culling and both DX9
switches on. Let loading settle and give the laptop time to reach a
stable temperature. Leave the player still in the automatic tests.
The camera is locked for the two fixed views. The mall repeats the same
yaw and translation for both variants. Moving the player interrupts
those recordings. No test changes saved settings.

| Scene | Command | Comparison and nominal duration |
| --- | --- | --- |
| Empty view, solid terrain | `/profiler start client solid_check` | 0.1, previous, candidate · 12 min |
| Warehouse, direct SWVP | `/profiler start client warehouse_check` | Full static ranges, previous, candidate · 12 min |
| Warehouse, buffered path including HWVP | `/profiler start client warehouse_check` | 0.1, previous, candidate · 16 min 48 s plus 3 min 36 s of diagnostics |
| Shopping centre | `/profiler start client mall_check` | Previous and candidate · 10 min 40 s |
| Server route, previous | `/profiler start client server_walk_p` | Wait 3 s and walk the usual route. Stop with `/profiler stop` |
| Server route, candidate | `/profiler start client server_walk_b` | Repeat from the same point and stop at the same landmark |

Repeat the original matrix with Solid on the GMA3150 and the other
scenes on all three devices. Save each original profile and the matching
client log. These tests compare paths in one executable. The P column
(`Previous`) keeps the empty passes, eager mob grid and per-group static
checks of `f002782c3c`. B (`Full`) includes the three changes under review.
Check B against P even if both beat A. In the direct SWVP warehouse
only, A (`FullStatic`) bypasses static clipping. The other three-way
tests use the 0.1 Entity control as A. An absent column has zero
measured frames. Do not include that column in an average.

The three-way comparisons run each permutation twice. The Solid and
direct SWVP warehouse blocks have 2 s warm-up and 18 s measured.
The buffered warehouse uses 3 s and 25 s respectively. Its extra six
rounds run A, B and B without resident item buffers, with 2 s warm-up
and 10 s measured per block. These probes are excluded from the primary
totals. In the mall ten balanced pairs use 2 s warm-up, 15 s turning in
place and 15 s turning with translation. The route records ten-second
segments until manual stop. Compare workload, frame tails and elapsed
time along with FPS. The two walks are independent trips.

* In an empty view, verify zero input, draws and eligible mobs.
  `empty_passes` counts avoided dynamic conversions in B.
  `mob_wall_passes` should stay zero when there is no eligible model.
  Compare `geometry_ms`, `convert_ms` and `entities_ms`. A nested
  conversion span is already part of the renderer's work.
* In the warehouse and mall compare `static_input`, `static_sent`,
  `static_skipped`, `static_draws` and `static_submit_ms`. The new
  `static_inside` counts vertices covered by one containment test on
  the current view. Only SWVP with user indices builds these bounds.
  P and B must agree on visible ranges for the same input and camera.
  Check the number of loaded, tested and hidden mobs too.
* `present_ms` covers the DX9 finish span including EndScene and Present.
  Only the separate buffered warehouse probes time the calls individually.
  Divide `end_scene_ns` and `present_call_ns` by successful frames.
  `present_cpu_ns / present_cpu_n` estimates CPU time charged to the
  calling thread. Windows time accounting is coarse. Use whole blocks.
* In the same probes, sample D3D9 queries every 16th frame, with no flush
  or wait. Use `gpu_frame_ns / gpu_ready` for elapsed command-stream
  time through EndScene and `gpu_entity_ns / gpu_entity_n` for the
  opaque interval between solid and translucent terrain. These intervals
  can include GPU idle time. Check `gpu_issued`, `gpu_bad` and
  `gpu_unsupported`. Pending results are discarded at block boundaries.
  A zero denominator means no measurement. An EVENT issued just before
  Present may still be pending when it returns (`event_pending / event_n`)
  or at the beginning of the next render (`event_later`). Check
  `event_issued` and `event_bad`. These measurements do not establish
  display cadence or the exact depth of the driver queue.

Remove the branch-only profiler commands, reference code and `entity-probe`
feature after the recheck. Keep the capture-only entity counts and F3
timings.

### DX9 entity regression suite

[Measurements leading to this build](legacy-d3d9-perf.md#entity-coverage-on-both-vp-paths-15-december)

Use the Win7 executable from the PR on each of the GMA3150 (SWVP),
Radeon 4570 and GT 310M (HWVP). Run once per scene on each machine.
Use first person, the default pack, uncapped FPS, VSync off, and the usual
distances and resolution for that machine. Keep power and graphics settings
stable. Set Entity Culling to Asynchronous and leave both Direct3D 9 switches
on. Let chunk loading settle. Do not change settings during a capture.
The test selects variants internally and never writes preferences.

| Order | Scene | Command | Stop |
| --- | --- | --- | --- |
| 1 | Server warehouse facing the chests | `/profiler start client server_standing` | Automatic |
| 2 | Single player facing opaque terrain with few or no entities | `/profiler start client single_standing` | Automatic after about 10 min 36 s |
| 3 | Mall facing shelves, frames, carts and stands | `/profiler start client mall_standing` | Automatic |
| 4a | Start of the server route, control | `/profiler start client server_walk_a` | `/profiler stop` at the landmark |
| 4b | Same start, route, pace and end, candidate | `/profiler start client server_walk_b` | `/profiler stop` at the same landmark |

For 1–3 stand still until the profile saves. The camera locks to the starting
pose for each run. Only the mall moves the render eye. Player displacement
over 0.05 blocks on any axis releases the camera and interrupts the test.
Avoid server AFK kicks. For 4a and 4b wait three seconds at the start,
then walk for roughly 150 seconds. Walking has no time limit or scripted
camera. Save **five** original `.hzperf` files and the matching log per
machine. Copy the log before restarting. Note any visual errors and the
approximate time of a perceived hitch. A manual stop during standing
preserves the data and reports an incomplete run.

#### What the client compares

A (`Reference`) runs the 0.1 Entity control from `e976bb861b` inside
the current client. It uses live shelf and frame items, unshared cart
poses, original polygon conversion, batching, foil and submission.
It bypasses the new wall checks, resident item packets and static range
filter. The boat depth fix, profiler, device, world, terrain and shared
client code stay common. Use this to measure changes in the Entity path.
A comparison of two entire releases would need separate executables.

B (`Full`) uses the candidate for the actual device. On a reference
transition reset the section and resident geometry caches and the compact
entity page. The following warm-up has its own time and upload counts.
The order is AB, BA, BA, AB, AB, BA. Each arm gets 3 s of warm-up per
block and 6 × 50 measured seconds. In the mall each 50 s comprises
25 s of turning in place and 25 s with the same yaw plus lateral motion.
Each five-second period uses ±6° yaw and two ±0.18 block sweeps.
The other standing tests keep the initial eye and angles throughout.

The single-player test ends here. Warehouse and mall continue with
four diagnostic rounds. Each round includes B twice, with controls
interleaved among variants. Reverse each second round and rotate the
order halfway through. Each entry adds 2 s of warm-up and 10 measured
seconds (5 + 5 in the mall). Skip groups with no relevant work during
measured B blocks and log `no_work`. The mall always exercises both
switches separately. A switch without eligible objects gives no
performance estimate. With every group active the warehouse takes
26:36 on SWVP and 21:48 on HWVP, the mall 27:24 and 22:36 respectively,
plus rounding to frame boundaries. Direct-memory probes require the
device's actual user-index path.

| Diagnostic arm vs Full | Change in this arm |
| --- | --- |
| `NoMotion` | Disable the extra translated-eye checks, including moving mobs. Mall only. |
| `NoMobWalls` | Disable just the extra adaptive mob pass in both phases. |
| `NoDecorWalls` | Disable additional frame, cart, stand and dynamic block checks. |
| `NoShelfWalls` | Bypass the shelf wall pass including special-item bounds tested there. |
| `LiveItems` | Use live shelf and frame paths, including their original visibility and copying work. |
| `NoResident` | Keep templates and visibility, expand deferred packets into the ordinary converter. |
| `EagerItems` | Emit complete source meshes. This also removes checks that need deferred bounds. |
| `NoCartSharing` | Build cart models separately. |
| `NoReplay` | Disable face replay and runs while retaining UV plans and uniform conversion. |
| `NoFlat` | Use the ordinary converter on uniform faces. |
| `NoUvPlans` | Map polygons directly on cache misses. |
| `NoBatchReuse` | Allocate fresh ordered batch lists. |
| `NoCompactFoil` | Map and draw glint on the main atlas. |
| `StagedDynamic` | Use the staged dynamic stream on SWVP. |
| `FullStatic` | Submit the complete original static ranges on SWVP. |
| `ResidentItems` | Use resident vertex buffers instead of direct SWVP item submission. |
| `NoItemFilter` | Send both sides through the direct SWVP item path. |
| `NoItemJoin` | Keep individual direct SWVP item runs separate. |
| `NoItemLayout` | Use main atlas placement and original local origins for SWVP items. |

#### Reading the measurements

Use the `DX9 regression` marks in the capture and log. Check SHA, actual
VP and direct status, adapter, resolution, culling mode, switches, pack,
worker availability, draw counts, and the final `complete` flag. The first
header gives the maximum block count. The diagnostics mark gives the
actual remaining number after checking B activity. Use only the end
marks for measured phases. Warm-up, main, probes and route segments are
distinct. A final partial walk segment belongs to that route. The result
mark totals all measured main or walk frames and seconds, excluding probes.

Compare total frames divided by total measured time, paired milliseconds
per frame and consistency across rounds. Check the per-window frame,
upload, `Present` and successful return interval (`gap`) distributions.
The nearest-rank p50, p95, p99, p99.9, maximum, mean of the slowest 1%,
absolute adjacent frame differences and counts over 16.67, 33.33 and
50 ms describe client pacing. A DX9 API return cannot establish scan-out
cadence. Keep sample counts and examine the specific slow frames. Do
not average percentiles into a supposed whole-run percentile.

Check `dynamic_draws`, `dynamic_binds`, `static_all_draws`, `static_binds`,
`up_vertices`, `up_fallbacks`, `replay_quads`, `uv_calls`, `uv_hits`,
`compact_foil`, `scratch_batches`, item and wall counters. Ordered markers
make `dynamic_input` smaller than logical model vertex counts. Confirm
that resident plus restored work, source counts and culling decisions
explain any changes. Keep nested spans separate. Match the two walks by
the first and last views of their ten-second segments, chunk loads, uploads
and entity populations. Treat unmatched sections as different workloads.
The diagnostic deltas overlap and cannot be summed. Flag a regression for
a targeted repeat if work differs or the signs vary between rounds.

Keep `legacy-d3d9-coverage-test` and the branch packaging switch temporary.
Remove both and the reference modules before merging. Retain normal
settings and conservative visibility rules. Review boats on water,
patterned banners in hand and placed, villager arms, doorways, glowing
outlines, guardian beams, moving items and wall edits on actual hardware.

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
