# DX9 Solid trials

The three standing TS2 test-world captures measured 8.68–8.99 ms/frame in
`terrain solid` and 0.39–0.40 ms in `terrain indices/cold draws` with TS2
active (per-capture medians of three slot means, rounded). The server control
measured 25.44 ms, 0.89 ms and 15.44 ms in the Solid draw, Solid preparation
and entities intervals respectively. These are render-thread wall times on
the GMA3150. Both Solid arms use the accepted TS2 translucent path.

## Final DX9 regression check

Use the same graphics preset, direction and power settings within each
location on each laptop. Select DX9, disable VSync and Battery Mode, keep
block face culling enabled and set Max Framerate to Unlimited. Keep the
same display mode for both walks. For exclusive fullscreen, check
`exclusive_requested=true`, `chain=implicit`, `windowed=false` and the
refresh rate in the graphics marker. Check the actual VP, GPU vendor and
device IDs, build SHA, terrain radius, color depth, fog and backbuffer.
Keep the client in focus and prevent idle sleep while testing.

### Terrain v9

On the GMA3150 start the client, enter a world and check that terrain
appears. The software VP policy is unchanged. The new HWVP encoder and
shared-upload experiment do not run there. The previous software VP Walk B
spent 0.028 ms/frame on full vertex packing and 0.030 ms/frame on the CPU
shadow, with an average frame close to 50 ms.

| Machine | Selected chunks | FOV | Exclusive Hz | `terrain_final` | Walk | `dx9_limit` |
| --- | ---: | ---: | ---: | --- | --- | --- |
| i7-640M / 310M | 16 | 90 | 100 | Warehouse, mall | A and B | Mall |
| M320 / 4570 | 9 | 70 | 60 | Warehouse, mall | A and B | Mall |

Use the previous 1366×768, 32-bit preset with fog and four mip levels.
The earlier profiles recorded an effective radius of nine on both devices. Keep the selected distances above for reproducibility.
Run each test as `/profiler start client <name>`. Save five client profiles
per HWVP machine and the session logs, labelled by location and machine.
The walk commands are `terrain_walk_a` and `terrain_walk_b`.

`terrain_final` runs for 5 min 20 s. Leave 1.5 blocks of clearance on each
side. The camera completes the same turn and lateral movement every 10 s.
The trial leaves player input, server position and view distance alone.
The schedule is `AB BA AB BA`. Each 40 s slot requests a full reload,
allows 20 s for warmup and measures two complete sweeps. The automatic pan
suppresses the AFK cap. Focus, native caps and the actual VSync setting
are recorded.

A reproduces the terrain policy of `main` at
`ae1211cb0b95ed4ac32db5074ef6f349a6430620`. B uses the same policy function
as startup and restoration. The same executable runs both arms with Entity,
display handling, profiler and settings in common. Measure pacing separately.
This comparison cannot detect a cost shared by both arms, such as presentation
code in the new client. Use the display trial on HWVP for mode-specific
issues and check F11, focus recovery and the active chain on each driver.

| VP | A | B |
| --- | --- | --- |
| Software | Page TS, Fine Solid with original clusters and plan cache | Spatial TS with conservative view clipping, direct Solid planning, face bands, 128-vertex gaps, edge and interior tests |
| Hardware | Page TS, Fine Solid with stable index buffers and plan cache | v8 D, spatial TS with exact plan reuse, fast packing and shared upload storage on VS2, same Fine Solid policy and cache |

The v9 hardware baseline is `ts_mode=2` and the candidate is `ts_mode=5`.
The latter is the [winner of the v8 Radeon comparison](legacy-d3d9-ts.md#radeon-v8-results).
Check for `pack_fast=pack_calls` in B with hardware VS2 and a nonempty
sample, and zero fast calls in A. Both use the shared quad IB. Software VP
uses mode 0 for B, the Full layout and no fast calls.

For rebuilds and complete terrain blocks, `pack_sync_ns`, `pack_sync_calls`,
`pack_sync_vertices` and `pack_sync_bytes` isolate synchronous operations.
Subtract from the pack totals to obtain the installed worker contribution.
Total vertices equal `pack20 + pack28 + pack32`. Use ns/vertex when server
updates differ between arms. Worker durations can overlap frame processing.
`shadow_copied` counts raw pending-shadow copies on synchronous updates.
`page_copied` counts bytes copied into temporary synchronous upload pages,
and `page_eligible` is the subset fitting a single page. Compare against
`shadow_saved` and `page_saved` for the two steps independently. These are
CPU byte counts. The driver upload is tracked separately in `mesh_bytes`.

Compare the four adjacent B minus A results per location. Keep each
difference, the median, FPS from total frames and duration, frame p95/p99,
thread cycles per frame and second, encode cycles, Solid and TS spans,
Present, mesh jobs, transfers and GPU sample coverage. Retain slow frames.
Separate reload work from steady rendering. Report residual dirty sections
and avoid claiming a complete rebuild time when they remain.

A complete slot has a new inventory with `stale=0` and four five-second
blocks. A slow reload can emit `DX9 terrain missed` and resume at the next
ten-second boundary. Exclude incomplete pairs from the primary estimate.
Check the number of shifted and turned frames, actual pages or spatial
plans, clipping indices, direct frames, cache hits, draw counts,
GPU counter validity, hidden frames, resets, changes in weather, entities
and uploads. Check `cap_frames=n`, `min_cap=260`, `capped=0`, `unfocused=0`
and `vsync_frames=0`. Flag any contamination before comparing. GPU timings
remain sampled command-stream intervals on supported HWVP devices.

### Walk v2

Run `terrain_walk_a` and `terrain_walk_b` from the same point and direction.
Start moving at GO, take the usual server route for about 150 s and run
`/profiler stop client` at the same destination. Keep natural streaming
and server effects. Match the route by elapsed time and cumulative
distance. Speed changes can shift a loading spike into an adjacent window.

Both VP paths now record the first 17 fields documented under HWVP walk
regression check, then four times in microseconds for immutable mesh
vertex buffer creation, Lock, copy and Unlock, a validity flag and game
thread cycles since the previous completed frame. The four timing totals
overlap uploads or submission. Compare their sums to `vb_create_us`,
`vb_lock_us`, `vb_copy_us` and `vb_unlock_us` in the corresponding block.
Rows are split into parts of at most 160 frames. The distance column
resets at each block. A manual stop saves remaining completed frames as
`partial=true` with a `DX9 walk tail` summary. Its `end` is the next
scheduled boundary. Include these rows when matching distance and keep
them separate from full time blocks. No absolute coordinates are saved.

### Limiter v4

Run `dx9_limit` once per laptop in a scene that exceeds 30 FPS uncapped.
The 4 min 48 s trial uses 24 slots of 12 s with 2 s warmup and two
5 s pans each. The second half repeats the first in reverse order.

| Slots in first half | Target | Sequence |
| --- | --- | --- |
| 1 | Unlimited | Original |
| 2–4 | 100 | Original, Efficient, Precise |
| 5–7 | 60 | Precise, Original, Efficient |
| 8–10 | 30 | Efficient, Precise, Original |
| 11–12 | 200 | Original, Efficient |

Original is the sleeping limiter in main. Efficient adds the conditional
Win7 timer request. Precise uses the original spin tail. Check actual caps,
positive waits, late wakes, `timer_requested`, spin frames, cycle coverage,
limiter and total thread cycles per frame and second, and interval p95/p99
in both halves. A cap above throughput only tests the path without
waiting. CPU cycles omit power costs of a system-wide timer request.

### Prior 310M repeat on a9131456be

For the first 145 s of both walks A covered 731.32 blocks and B 744.01.
B used 2.22% more game thread cycles per frame and 1.38% more per second.
Matching 744.01 blocks gave 102.42 and 102.15 FPS, respectively, with
10.46 and 10.61 million DX9 encode cycles per frame. Both staged 7,281
sections. A had 1,743 synchronous conversions and B 1,682. Near 520 blocks
both uploaded about 14.2 MiB in one frame lasting over 120 ms.

At 100 FPS Efficient used 46,674 cycles per limiter call compared with
2,127,935 for Precise. Whole-thread cycles per second were 7.5% lower.
At 60 FPS Efficient held 59.99 FPS and Precise reached 50.10. Keep the
player's choice until results from the other machines are available.

## Acceptance criteria

Optimize frame time during gameplay. A fixed camera is useful for repeatability
and checking draw counts. A gain confined to an identical view is insufficient
to adopt a change. Check moving views, frame p95, CPU planning cost, uploads
and the server control. Distinguish local camera motion from streaming new
chunks. A claim about streaming needs a traversal with actual mesh arrivals.
Keep full geometry, fog and the intended visual output in both arms.

The current baseline keeps the Solid1 plane index, Solid2 gap rule,
Solid3 edge bounds and Solid6 detail groups. They act on the visible ranges for the current camera.
The renderer checks section revisions, residency, device state and resulting
ranges before it can reuse a plan. A new view can produce the same ranges.
The exact-view shortcut from the original Solid6 trial has been removed.

## Solid1

A uses Fine plus the existing gap coalescer. B additionally clips the ends of
existing resident draw ranges by face direction. At mesh conversion it checks
both triangles of every candidate quad and indexes its section-local face plane
into one of 17 conservative whole-block bins. Each populated threshold stores
the smallest original contiguous vertex range containing every face that might
face that eye. Fractional planes round outward to retain geometry, with an
additional 1/16 block allowance near a plane. This requires no mesh reorder.
The frame uses the index only on axes where the eye lies within the section
slab (including the allowance). The existing cluster window and plane window
intersect before the usual 512-vertex gap rule. Bridging may submit some of the
rejected vertices again. Sloped and mixed-winding packets, overhangs outside
the indexed axis, small packets and cold direct submissions use their existing
rendering path.

## Reproduce

1. Use the Win7 DX9 test client on software VP with section face culling enabled.
   Keep the scene, camera and settings fixed between slots.
2. Run `/profiler start client solid1_ab` in the test world. The same command
   profiles the local client while connected to the control server.
3. Each capture takes ten minutes and contains three windows per arm (AB, BA,
   AB). Each switch refreshes the meshes and waits at least 25 seconds and
   for the upload backlog before marking the measurement interval. In the original Solid1 build, normal
   play, cancellation and completion used A. Completion restores the accepted default of the running build. For repeatability use three
   test-world captures and one server control at the previous viewpoints.
4. Read the local capture with
   `cargo run -p horizon-perf --example dx9_ts -- FILE.hzperf`.
   Compare the median **Solid + plan**, FPS and typical one-second frame p95.
   Inspect entities and TS for changes in workload on the server. The
   analyzer uses only complete render-thread blocks within measured windows.

The capture and log record the actual Solid draw count, final resident vertex
ranges (summed after gap coalescing), vertices removed by the new plane test
before coalescing, cold shadow bytes and the resident plane-index payload in
bytes. Work snapshots with cold geometry are listed separately. The optional
`d3d9_solid_face_index` CPU span covers index construction during conversion.
A has zero plane-index payload and zero plane-trimmed vertices.

In the host geometry check a synthetic packet of 16 parallel quads facing +X
at x=15 through x=0 submits 16 of 64 vertices for an eye at x=3 under B,
keeping the edge-on plane. This exercises the algorithm; hardware speed and
scene coverage must be measured in the paired runs.

## Solid1 measurements on GMA3150

All four captures used software VP. Each of the 24 slots supplied 70 seconds of
complete render-thread blocks. Solid + plan is the median of slot means. FPS
uses total measured frames divided by measured time. Frame p95 below is the
median of the slot-level typical one-second p95 values.

| Capture | Solid + plan A / B, ms/frame | FPS A / B | Typical frame p95 A / B, ms |
| --- | ---: | ---: | ---: |
| s1_1 | 8.044 / 7.866 | 48.95 / 49.16 | 24.31 / 24.25 |
| s1_2 | 7.962 / 7.774 | 49.30 / 49.50 | 23.95 / 23.82 |
| s1_3 | 8.158 / 7.889 | 48.31 / 48.84 | 24.78 / 24.48 |
| s1_server | 21.069 / 18.462 | 16.34 / 17.44 | 65.81 / 62.36 |

Across nine test-world slots per arm, Solid + plan fell from 8.044 to 7.819 ms
and FPS rose from 48.85 to 49.17. Median planning time rose from 0.160 to
0.174 ms. The resident index payload was 64,896 bytes. The B snapshots showed
1,156 vertices rejected by face direction before coalescing. Median final
submitted vertices fell from 22,436 to 22,024, with 30 draws for both arms.
The vertex delta includes the final batch layout. On the server the payload
was 155,892 bytes, planning took 0.333 / 0.364 ms, and median submitted
vertices were 67,587 / 55,232. Entities also fell from 15.476 to 14.495 ms in
this single capture, so they contributed to the measured frame-rate difference.
Solid1 B became the baseline for Solid2.

## Solid2 experiment

Use `/profiler start client solid2_abc` from the same stationary viewpoint and
settings. Each 9 min 45 s capture contains three windows per arm in the order
ABC, BCA, CAB. The client reloads the section meshes at each switch, warms
up for at least 25 seconds, and waits for the upload backlog to drain.
Use the existing analyzer, three captures in the test world and one on the
control server. The original Solid2 build restored Solid1 B on completion or early stop.

| Arm | Minimum gap for splitting a contiguous draw | Internal face gap lookup |
| --- | ---: | --- |
| A (accepted Solid1 B) | 512 vertices | Off |
| B | 128 vertices | Off |
| C | 128 vertices | On |

B measures whether saving more software-transformed vertices pays for extra
draw calls. C also indexes the longest consecutive hidden run inside the
packet's outer window for each camera-plane threshold. Only a run of at least
32 back-facing quads qualifies at build time. Camera and frustum clipping and
arena slice boundaries can shorten it. The normal coalescer decides which
resulting gaps to bridge. Build cost is bounded by the packet's 17 plane bins.
Every arm preserves vertex order and uses TS2.

For B versus A inspect the final submitted vertices, actual draws and the
`bridged` count after coalescing. For C versus B inspect `interior_removed`
before coalescing, final work, resident index bytes and Solid + plan wall time.
Inspect full-frame throughput, typical frame p95 and the entity interval in the
same windows. The same measurement definitions apply to Solid2.

## Solid2 measurements on GMA3150

All 36 slots supplied 35 s of complete render-thread blocks. Each arm has nine
slot means across three test-world captures and three slot means in one server
capture. Draws and vertices are medians of slot-level resident snapshot means.

| Scene | Arm | Solid + plan (ms/frame) | FPS | Typical frame p95 (ms) | Draws | Submitted vertices |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Test world | A | 7.827 | 49.10 | 24.55 | 29 | 22,024 |
| Test world | B | 7.604 | 49.82 | 24.25 | 31 | 21,692 |
| Test world | C | 7.601 | 49.94 | 24.04 | 30 | 21,692 |
| Server control | A | 18.402 | 17.18 | 63.20 | 105.5 | 55,440 |
| Server control | B | 18.174 | 17.34 | 62.84 | 133.5 | 50,812 |
| Server control | C | 17.859 | 17.47 | 61.74 | 120 | 50,960 |

Solid2 B became the baseline for Solid3. The three test-world captures each favor
B over A by 0.164, 0.284 and 0.268 ms/frame respectively. On the server the
smaller gap bridged 440 previously rejected vertices per sampled frame versus
5,068 in A. Fewer vertices can offset extra draw calls under software VP.
The server's three within-block Solid + plan differences (B minus A) were
−0.567, −0.717 and +0.446 ms/frame. This single control supports the change in
workload; the server timing effect remains uncertain. C removed zero extra
interior vertices in all four captures and allocated additional index memory.

## Solid3 experiment

Use `/profiler start client solid3_ab` at each previous stationary viewpoint
with software VP and block face culling enabled. Record three test-world runs
and one server control with the same settings. Each capture lasts 12 minutes,
with four pairs of 90 s slots in the order AB, BA, BA, AB. All slots reload
and wait at least 25 s for warmup and upload completion. A usual full slot
contains 60 s of complete measured blocks. The analyzer prints B minus A for
each pair. Keep the sign and size of all four differences when interpreting
small gains; record the frame p95 and changing entity load alongside them.

A is Solid2 B. New B adds a section-local index on software VP. It checks the
ends of the surviving range only for sections crossing the frustum. Each box
covers at least eight consecutive quads, rounds outward to eighths of a block
and uses the same padded clip test as the existing frustum plan. An unknown
box keeps its geometry. The extra box payload is bounded at 6 KiB per indexed
section. Original packet order, the 128-vertex split threshold and TS2 apply
to both arms. The original Solid3 build restored A outside the trial.

Compare `edge_removed` (before coalescing), final submitted vertices, draws and
Solid + plan. `edge_tests` counts group bounds examined per sampled resident
frame and `edge_bytes` measures allocated resident box payload. The optional
`d3d9_solid_edge_index` span covers index construction during conversion.

## Solid3 measurements on GMA3150

All 32 slots contributed 60 s of complete render-thread measurements and 13
resident work snapshots each. The three world captures ran in one process.
The server capture ran after a client restart. Each difference below compares
two arms within the same capture. Times are ms/frame.

| Scene | Solid + plan A / B | FPS A / B | Typical frame p95 A / B | Paired Solid + plan B minus A |
| --- | ---: | ---: | ---: | ---: |
| Test world 1 | 7.689 / 7.766 | 49.25 / 49.20 | 23.92 / 23.89 | +0.028, +0.027, +0.127, −0.050 |
| Test world 2 | 7.752 / 7.694 | 49.28 / 49.14 | 24.39 / 24.26 | −0.004, +0.062, −0.411, +0.071 |
| Test world 3 | 7.790 / 7.662 | 49.12 / 49.44 | 23.81 / 23.64 | −0.017, −0.114, −0.181, −0.178 |
| Three world captures | 7.771 / 7.684 | 49.22 / 49.26 | 23.97 / 23.78 | median −0.011 |
| Server control | 17.988 / 17.299 | 17.74 / 17.99 | 60.69 / 60.29 | −0.698, −0.922, −0.707, −0.497 |

B becomes the new software-VP default. In the test world it submitted 20,996
vertices versus 21,692 in A, with 30 versus 31 draws. It examined 89 extra
edge groups per sampled frame and planning rose from 0.396 to 0.485 ms.
The small world timing benefit varied across repeats. On the server B sent
about 47,896 vertices versus 50,904, with 122.7 versus 126.8 draws. Planning
rose from 0.379 to 0.491 ms but the Solid draw fell from 17.609 to 16.809 ms.
Edge index payloads were 61,392 and 150,336 bytes respectively. Server Entity
cost was 14.123 / 14.171 ms in A / B and slightly higher in B in every pair.
The earlier interrupted server attempts were excluded. The cause of the
reported higher Entity cost before restarting is undetermined.

## Solid4 experiment

Run `/profiler start client solid4_ab` three times at the previous test-world
viewpoint and once at the server control viewpoint, with the same settings.
Each capture uses four pairs, AB, BA, BA, AB, over twelve minutes. Normal play,
completion and cancellation use the accepted Solid3 B.

A is Solid3 B. In the new B, a surviving indexed packet can inherit full
frustum containment from its parent face bucket. All packets in the bucket
share one padded bounds test per section per frame. If the parent is wholly
inside, child coarse, fine and edge frustum tests can be skipped. Partial or
unknown parents use A's tests. Back-facing planes and gap coalescing still
apply. The two arms use the same mesh and indices. Only the initial slot
forces a mesh reload so allocator placement stays matched between arms.
Each slot still waits for the usual warmup and upload backlog. Ordinary
world updates continue throughout the capture.

Compare paired `terrain indices/cold draws`, Solid + plan, and full-frame
timing. Inspect `parent_tests`, `contained_packets` and `edge_tests` for
the cost and coverage of the shortcut. With the same camera, resident scene
and arena layout, both arms should produce the same plane/edge trim counts,
draws and final vertex ranges. Host geometry comparisons across 801 synthetic
views exercised movement, partial containment and back-facing planes.

## Solid4 measurements on GMA3150

All eight slots in each of the four captures contributed 60 seconds of measured
blocks and 13 resident snapshots. The A / B columns give the medians of the
slot means in ms/frame. The final column gives the median of the adjacent pair
differences, preserving the comparisons within each run.

| Scene | Planning A / B | Solid + plan A / B | Paired Solid + plan B minus A |
| --- | ---: | ---: | ---: |
| Three test-world captures | 0.216 / 0.211 | 7.378 / 7.473 | −0.004 |
| Server control | 0.488 / 0.480 | 17.854 / 18.091 | +0.180 |

At the world viewpoint B tested 49 parent boxes per sampled frame, skipped
child checks for 11 packets and reduced edge tests from 89 to 81. A and B
submitted 21,004 vertices in the first capture and 20,940 in the other two.
Seven of twelve pairs favored B, with differences from −0.111 to +0.272 ms.
On the server, 84 parent checks covered 26 packets and reduced typical edge
tests from about 314 to 293. All four pairs favored A on Solid + plan
(B minus A was +0.130, +0.102, +0.372 and +0.230 ms). Server workload varied
between slots. Solid3 B remains the baseline.

## Solid5 experiment

A uses Solid3 B and its section-level fog program. On software VP, B checks
whether a simpler supported shader gives the same fog for an entire existing
draw. Its bounds include all vertices covered by the draw, including gaps that
the coalescer bridges. Unknown bounds keep the section shader. B classifies draw bounds
against the current camera and fog on every frame. Ordinary play and stopping
the capture use A.

Compare the paired Solid + plan times, planning alone, and frame p95. For the
same resident geometry, compare submitted draws and vertices as a control.
The report shows how many eligible draws and vertices used a simpler shader
and how many bytes the draw bounds and work buffers occupied. These counts
distinguish low coverage from a saving offset by setup and shader switches.

## Solid5 measurements on GMA3150

All four 720 s captures finished on HAL software VP at 1024×600. Each of the
32 slots had 60 s of complete timing blocks and 13 resident snapshots.
All 416 snapshots recorded zero eligible draws, zero specialized draws and
zero plan bytes. The driver initialized PS 2.0 fog, but the section programs
at these viewpoints already required no position input. The captures cannot
distinguish disabled fog from sections outside the varying part of the curves.
The tester subsequently confirmed that the distance fog option was off.
The old startup message recorded shader support only.

| Scene | Solid + plan A / B (ms/frame) | Median paired B minus A (ms/frame) | FPS A / B |
| --- | ---: | ---: | ---: |
| Test world 1 | 7.328 / 7.333 | +0.010 | 50.09 / 50.09 |
| Test world 2 | 7.253 / 7.332 | +0.087 | 50.58 / 50.00 |
| Test world 3 | 7.461 / 7.465 | +0.000 | 49.86 / 49.98 |
| Three world captures | 7.328 / 7.398 | +0.017 | 50.18 / 50.02 |
| Server control | 16.983 / 17.036 | +0.032 | 17.84 / 17.79 |

The table uses medians of slot means, medians of adjacent pair differences
and measured frames divided by measured seconds. The timing differences
cannot establish the cost of switching shaders with zero observed switches.
The analyzer now flags unexercised slots in these old profiles.

## Moving Solid5 retest protocol

The retest used `/profiler start client solid5_fog_ab` at the test-world,
server and mall viewpoints. The old `solid5_ab` spelling
also starts this retest. The profile records the new name. Leave the player
and mouse still with at least 1.5 blocks of clearance on each side.
Both arms temporarily render with distance fog enabled using the regular
world and server distances. The saved setting stays intact. Stopping with
`/profiler stop client`, finishing or disconnecting removes both overrides.

The first warmup runs B. Starting at ten seconds, check successful shader
changes on ready frames and sample eligible draws once per second. After
at least 25 seconds and ten ready samples, stop if B never used a simpler
shader. A short profile preserves the reason (`no_eligible`, `no_switches`
or `unready` if the scene was still not ready at 70 seconds). Send that
profile and the log before trying additional runs at the same viewpoint.
Every client DX9 capture records settings and device data at startup. Trial
measurements also record the setting, temporary override, effective switch
and latest terrain fog curves in the log and the profile.

Both moving commands use eight 90-second slots in BA, AB, AB, BA order.
The initial slot rebuilds the mesh. Both arms share arena placement while
normal mesh updates continue. The camera continuously sweeps ±55° in yaw,
±6° in pitch and ±1.5 blocks sideways every ten seconds. The offset is
render-only. It does not send player commands or force chunk loading.

Run `cargo run -p horizon-perf --example dx9_ts -- FILE.hzperf`. The report
uses full ten-second cycles after warmup and upload drain. It checks that
at least 90% of frame steps include each kind of motion. It reports
reused Solid plans, frames with uncached meshes and mesh bytes uploaded
over the sampled intervals. Timing includes cold frames. Work snapshots
separate cold and resident geometry. Four complete pairs are required for
the aggregate comparison. The fog retest also requires confirmation of
enabled fog in both arms and successful specialized draws in measured B
intervals. Compare B minus A within the new capture.

## Solid5 retest on GMA3150

Keep A (Solid3 B). The per-draw specialization in B cost time in **all
20 adjacent pairs**, including the twelve test-world pairs. All five profiles
from `eb1abad305` contained eight complete slots with 60 measured seconds
each. All 40 measurement markers confirmed fog enabled in both arms, a
28–32 block distance ramp and software VP at 1024×600 RGB565, two chunks,
100% world scale, FOV 70 and VSync off. The saved fog setting was off.

| Scene | Solid + plan A / B (ms/frame) | Paired B minus A (ms/frame) | FPS A / B | Typical one-second p95 A / B (ms) |
| --- | ---: | ---: | ---: | ---: |
| Test world 1 | 9.672 / 9.885 | +0.234 | 44.54 / 43.94 | 26.44 / 26.71 |
| Test world 2 | 9.433 / 9.648 | +0.221 | 44.72 / 43.87 | 26.28 / 26.44 |
| Test world 3 | 9.403 / 9.678 | +0.276 | 44.52 / 43.92 | 26.47 / 26.65 |
| Three world captures | 9.434 / 9.719 | +0.253 | 44.59 / 43.91 | 26.40 / 26.68 |
| Server | 19.114 / 20.177 | +1.065 | 20.76 / 20.30 | 61.94 / 62.94 |
| Mall | 26.660 / 28.226 | +1.597 | 6.05 / 5.96 | 173.48 / 174.76 |

Times are medians of slot means. The paired column takes the median of
differences within adjacent pairs. FPS uses total frames over measured
seconds. The last column takes the median of slot medians of measured
one-second p95 readings. Server and mall each have one capture.

B specialized approximately 3.2, 29.4 and 31.1 draws per frame in the
test world, server and mall respectively. Resident snapshots show those
draws covered only 3.34%, 13.31% and 1.47% of eligible vertices. These
counts indicate coverage, not pixel cost. Extra planning alone cost
0.060, 0.148 and 0.188 ms/frame in matched pairs. Most of the increase
appeared in the draw interval. The profiles cannot separate driver work
from shader execution or establish the total cost of the Fog option.

The sweep changes the visible packets and their distances. A reused a
validated plan on about 14.7% of sampled frame steps in the world, 4.1%
on the server and zero in the mall. The server recorded mesh uploads.
No measured interval recorded frames with uncached mesh data. These runs
do not establish sustained streaming performance.

The mall profile had a median of 519 loaded entities in both arms. This
count includes entities outside the view. In the mall A spent 38.22 ms preparing entities and 69.74 ms in the opaque
entity pass including block entities, about 108 ms out of a 165 ms frame.
These are disjoint render-thread intervals. Conversion and submission
are nested inside the pass. Keep the mall as a separate high-load control.

## Solid6 with the Entity release from main

The `/profiler start client solid6_ab` captures cover the test world,
the server and the mall once each. Both arms run the same Entity release
from `ae1211cb0b` and TS2, with the user's normal graphics settings.
This trial uses the same twelve-minute sweep described above. Leave the
mouse and movement keys alone and allow 1.5 blocks of clearance on both sides.
Here the moving frustum determines which packet ends are outside the screen.

A uses the regular Solid3 edge test. Both arms build the same index.
B alone tests smaller boxes at both ends of surviving
draw ranges. Each parent holds up to four children covering at least two
quads each except short tails. The same outward rounding, padded frustum
and gap rule apply. Check extra tests, removed vertices, final submitted
vertices, draws, Solid plus planning time and frame p95. The additional
index costs up to 24 KiB per indexed section. This comparison excludes
its initial build cost. Only the analyzer retains support for reading
the retired `solid6_abc` format.

The first warmup verifies that B actually tested child bounds. A short
capture with `no_detail_tests` or `unready` records the failed probe.
Zero removed vertices with nonzero tests is a valid measurement of
unproductive work. Each one-second mark records frame counts and sums of
checks and clipped vertices for that interval. Final counts of submitted
vertices are still snapshots. The report checks that only B executed child
tests and reports entity preparation and the opaque pass separately.
The settings markers include entity culling and both async preferences.

## Solid6 measurements on GMA3150

Adopt B as the new moving-view baseline on software VP. All three captures
from `7883657303` completed four adjacent pairs with 60 measured seconds
per slot. The log and capture markers agree on RGB565 at 1024×600, FOV 70,
two chunks, software VP, fog off, Async Entity culling and both async
preferences on. All measured camera steps translated and rotated.

| Scene (UTC start) | Solid + plan A / B (ms/frame) | Median paired B minus A (ms/frame) | Faster pairs | FPS A / B | Typical one-second p95 A / B (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Test world (18:37:49) | 7.830 / 7.711 | −0.126 | 4/4 | 47.775 / 48.279 | 24.77 / 24.64 |
| Server (18:52:00) | 16.429 / 16.305 | −0.132 | 3/4 | 24.104 / 24.283 | 49.16 / 49.02 |
| Mall (19:04:45) | 23.580 / 23.357 | −0.224 | 4/4 | 15.788 / 15.821 | 69.61 / 69.64 |

Times use the same aggregation as Solid5 above. B added 0.056, 0.121 and
0.159 ms/frame to planning respectively. The paired draw savings were
0.181, 0.252 and 0.385 ms/frame. B removed about 508, 1,460 and 1,895
vertices per frame before coalescing. Mean submitted vertices in resident
snapshots fell from 22,472 to 22,060, 45,729 to 44,177 and 66,153 to 64,306.
In the mall the entity preparation and opaque pass together occupied about
20.08 ms of a 63.19 ms B frame with 519 loaded entities. The effect on
whole-frame time was small. The earlier fog capture used a different
build and graphics settings, so it cannot isolate any single change.

| Scene | A plan hits / frames | B plan hits / frames | Additional resident detail index (bytes) |
| --- | ---: | ---: | ---: |
| Test world | 1,869 / 11,465 | 925 / 11,586 | 245,568 |
| Server | 244 / 5,785 | 88 / 5,828 | 601,344 |
| Mall | 22 / 3,789 | 0 / 3,797 | 416,640 |

Both arms built the same index. These results do not price its initial
construction or sustained chunk streaming. A hit skips preparing the
whole set of batches after clipping. It still requires checking visibility
and submitting the terrain. The hit fraction alone cannot establish value.

## Solid7 and independent plan reuse check

Run `/profiler start client solid7_abc` once in each of the three locations
with the usual settings. Keep the player still with 1.5 blocks of clearance
on either side. The renderer moves the camera along the same ten-second
sweep in all arms. Stopping or disconnecting restores the normal camera
and Solid6 B. No arm switch requests a mesh reload.

| Arm | Change from the normal client | Comparison |
| --- | --- | --- |
| A | Solid6 B with full plan reuse | Shared control |
| B | Search inside each remaining packet for one off-screen run of at least 128 vertices | B minus A |
| C | Same clipping as A, rebuild batches directly in visible order every frame | C minus A |

B uses the existing smaller boxes. A visible probe rules out every start
that would have to cross it to qualify. A hidden probe expands until the
run meets a visible or unknown box. The longest qualifying run produces at
most one gap per packet. The first and last surviving groups stay intact.
The same padded frustum and slice mapping apply. The earlier Route C trial
used much coarser clusters and a 512-vertex minimum. Measure how many
vertices reach the driver and how many calls the finer splits add.

C skips saving section stamps, sorting and comparing the full plan and
looking up trims by binary search. It consumes the current frame's trims
in sequence. Resident vertex buffers, clipping, revisions, cold-frame
fallback, fog, materials and draw coalescing remain active. A and C should
produce identical geometry at a given pose. The nested spans
`d3d9_solid_validate` (final sort and comparison) and `d3d9_solid_batch`
(batch construction on misses, including any cold draws) are included
in `terrain indices/cold draws`. Do not add them again. Use C minus A to
evaluate the net cost including work avoided on hits.

Each 12-minute capture contains four triples in order BAC, CAB, ACB, BCA.
Each arm has the same mean slot position. The first 15 seconds of each
minute allow warmup and readiness checks. The analyzer retains four complete
ten-second cycles from each slot, 160 seconds per arm. It checks motion,
detail work, interior checks in B and bypassed frames in C. Zero removed
vertices with real checks is a valid result. A missing B comparison can
still leave four valid C/A pairs, and vice versa. Review the paired deltas,
frame time, p95, uploads and draw counts. Repeat a location if results are
ambiguous enough to affect the decision.

### Solid7 results on N455 / GMA3150

The three December 17 captures ran on SWVP, 1024×600, 16-bit, two chunks
with side culling enabled, fog and VSync disabled. All 36 slots passed
motion and workload checks. Rows are medians of four within-triple
differences, in elapsed milliseconds per frame. Hits are medians of the
four A percentages. A negative difference favours the tested change.

| Scene (UTC) | Plan hits A | Plan C−A | Frame C−A | Plan B−A | Solid draw B−A | Plan + draw B−A |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Test world 10:43:49 | 7.6% | −0.030 | −0.016 | +0.090 | −0.128 | −0.038 |
| Warehouse 11:10:39 | 1.6% | −0.058 | +0.198 | +0.151 | −0.211 | −0.062 |
| Mall 10:56:42 | 0.0% | −0.066 | −0.552 | +0.249 | −0.546 | −0.301 |

Direct planning won all twelve planning comparisons. At the highest hit
rate, batch construction cost an extra 0.007 ms/frame while the final
sort and comparison alone saved 0.018 ms/frame. Whole-frame effects
varied. Warehouse C−A ranged from −0.481 to +0.618 ms, with different
mesh upload volumes. Some of the mall improvement coincided with faster
Entity work. These captures isolate neither GPU time nor pure DX9 CPU.

Interior probes reduced plan plus draw time in 11 of 12 pairs. The two
changes were tested separately. Terrain v2 combines them in the normal
client and B. The combination and its HWVP cost need hardware results.

## Terrain v2 (SWVP diagnostics and historical HWVP runs)

The reference is the terrain policy on main at
`ae1211cb0b95ed4ac32db5074ef6f349a6430620`, including Entity. A and B run
in the same executable. Common instrumentation, data structures and dispatch
glue are shared. This comparison isolates terrain policy changes. A separate
stock executable would be needed to price the common code.

Run `/profiler start client terrain_auto` once per location. Use the test
world on N455/GMA3150 and the warehouse and mall on each of N455/GMA3150,
640M/310M and M320/4570. Stand in the usual spot and leave 1.5 blocks
clear to either side. Keep graphics, view direction, resolution and power
settings fixed. Leave block face culling on. A binding FPS cap or VSync can
hide throughput changes. Inspect the recorded effective settings and actual
VP mode. No settings are saved or forced.

The v2 schedule is `ABBA CDEFGHKIBJ JBIKHGFEDC ABBA`. It takes 23 min 20 s.
Each 50 s slot allows 20 s of warmup and records three ten-second camera
cycles. An arm that misses readiness cannot supply a full window. The first and last
ABBA groups give four locally paired B minus A differences with balanced
ordering. The two mirrored passes in between diagnose individual steps.
Their B slots are controls for nearby variants only.

| Arm | Translucency | Solid | Contrast |
| --- | --- | --- | --- |
| A | Main page order and honey handling | Main per-device policy | Reference |
| B | Spatial with view clipping | Direct planning with interior probes | B−A total |
| C | Spatial order | Main per-device policy | C−A TS order and batching |
| D | Spatial with view clipping | Main per-device policy | D−C TS view clipping |
| E | Same as D | Fine clusters on both devices | E−D HWVP clusters, SWVP repeat control |
| F | Same as D | E plus face bands | F−E face planes |
| G | Same as D | F with 128-vertex gap threshold | G−F splitting |
| H | Same as D | G plus edge groups | H−G edges |
| I | Same as B | Direct planning without interior probes | B−I probes without reuse |
| J | Same as B | Reuse with interior probes | B−J direct planning with probes |
| K | Same as B | Reuse without interior probes | K−H detail edges |

I−K repeats Solid7 C−A, J−K repeats Solid7 B−A and B−K tests the combination.
Interpret a step only when its counters
show work in that scene. Two samples per step are diagnostic. Repeat any
small or inconsistent result before choosing a device-specific policy.
The reference keeps the old SWVP cluster clipper and 512-vertex threshold.
On HWVP it skips both as main did. B uses the same conservative visibility
and range construction on both paths. HWVP retains compact vertex buffers
and cached multi-range index buffers. SWVP keeps direct ranges. Inspect
Solid index uploads when assessing HWVP.

### Mesh construction and streaming

Every primary A/B slot triggers a full reload of loaded, lit sections.
Separately compare the four paired resets with matching
graphics and requested section counts. Time to readiness ends on the first
frame where dirty sections, streaming, pending uploads and DX9 staging have
drained. A residual dirty set disqualifies that reset. This is frame-granular
latency including scheduling and submission. It does not wait for GPU idle.

Only the transitions within K→I→B→J and J→B→I→K retain the same mesh layout
and arena placement. The middle J→J boundary starts with a fresh rebuild.
All natural section edits and chunk arrivals remain active in every window.
Section counts, mesh worker CPU (Win7 x64), DX9 staging conversion, queue
time, synchronous conversion and upload bytes are captured during reloads
and during normal measurement, including walks. Win7 x86 reports mesh job
counts with worker CPU unavailable. Conversion timers measure elapsed
work on accepted sections. Synchronous conversion is included in render
thread upload time. Worker tasks may overlap.

### Server walk

Use `/profiler start client terrain_walk_a` and
`/profiler start client terrain_walk_b` for two separate traversals from
the same starting position. End each with `/profiler stop client`.
The capture starts immediately. A readiness message after the initial
reload (at least ten seconds) marks the first measured window. Walk about
150 seconds at the same speed, route and direction. Neither command
moves the camera or changes policy en route. Leave normal streaming,
entities and edits active. The two runs share no deterministic replay.
Compare route distance, section crossings, uploads, cold frames and
population before drawing conclusions. Stop, disconnect or normal
completion restores the default policy and drops diagnostic counters.

### Reading evidence

Use the client `.hzperf` file. Match the `DX9 terrain` marks by suite,
slot and arm with the render-thread spans for the same measured interval.
Compare complete five-second blocks, including slow frames and uploads
after warmup. Use equal numbers of blocks for both walks in a suite.
Calculate frame time from total wall time and frame count. For p95 and
p99 report the median of short-window percentiles. Each primary delta is
the median of four paired differences. The Rust `dx9_ts` example handles
the older Solid7 controls.

Preserve individual differences, Entity, Present and upload figures when
judging a result. Watch for stale layouts, inactive stages, altered graphics,
missing motion, hidden frames or resets. The detailed TS order/clip clocks
are sampled during warmup only. Measured slots retain stage spans and
constant-cost counters. Solid vertices and bridged gaps are sampled once
per second across the sweep, outside DX9 encode time. Counts of cuts precede
range coalescing.

The DX9 CPU counter sums render-thread kernel plus user time from
GetThreadTimes around begin and draw submission, ending before Present.
Windows samples this counter in coarse ticks. It can alias periodic
sleeps even in long captures. Cross-check CPU claims against raw cycles.
Encode, Present and section-upload intervals are elapsed times. Driver
waits can contribute to those elapsed times. Neither driver worker CPU
nor GPU execution is isolated by these measurements. The cache-validation
and batch spans nest inside planning. The aggregate terrain time adds
cache maintenance, planning, Solid drawing and translucency once each.

## Terrain v3 on HWVP

### Why separate the device policies

With v2, B improved frame time in all 12 automatic GMA3150 pairs
(+12.90% to +15.62% FPS across scenes). Both HWVP devices regressed in
all 16 automatic pairs. The Radeon 4570 lost 26.51% to 27.05% FPS. On
the GeForce 310M, fewer submitted vertices came with more CPU time
and frequent changes to the Solid index buffers.

| 310M v2 B minus A | FPS | DX9 CPU ms/frame | Solid IB KiB/frame |
| --- | ---: | ---: | ---: |
| Warehouse | −24.81% | +4.104 | +505.7 |
| Mall | −28.74% | +2.207 | +268.7 |
| Walk, one pair | −4.22% | +1.478 | +121.9 |

The 310M used nine chunks, FOV 90, 1366×768, 32-bit colour and fog.
The GMA used two chunks, FOV 70, 1024×600, 16-bit colour and no fog.
Cross-machine comparisons cannot isolate the effect of distance.
The full-plan hit rate of 57.5% during the 310M reference walk measures
frequency. F−B below tests the cost of obtaining those hits.

### Running the HWVP suite

Use the same 310M settings, block face culling enabled and VSync off.
Run `/profiler start client terrain_auto` once in the warehouse and once
in the mall. Allow 1.5 blocks of clear space to each side. Each recording
takes 20 minutes. The first 20 slots use `ABBA CBFB DEED BFBC ABBA`.
The four adjacent pairs at the ends of this sequence compare against
the same main revision with Entity as v2. The two mirrored middle groups
test individual changes on a moving camera. All slots retain the 20 s
warmup, 30 s measurement and separate reload counters described above.

| Arm | Translucency | Solid | Question |
| --- | --- | --- | --- |
| A | Main page order | Main HWVP | Baseline |
| B | Spatial order | Main HWVP | Cost of the new TS order and batching, default during play |
| C | Spatial with view clipping | Main HWVP | Does further TS clipping pay for itself? |
| D | Spatial order | B with face planes | Can shorter packet ends offset extra index updates? |
| E | Spatial order | D with a conservative four-block camera cell | Does stabilising the surviving ranges help? |
| F | Spatial order | B with direct planning | Are validation and reuse cheaper than rebuilding? |

Each HWVP arm skips cluster, edge and detail indices. Only D and E need
face bands. E keeps any face that could be visible from anywhere in the
camera cell. Neither D nor E opens interior gaps. The usual HWVP range
coalescing and hardware index buffer cache apply to every arm, including F.
The two B neighbours of each F check for drift. They share that F sample.

Slots 21–24 repeat `BFFB` with a two-chunk terrain radius. The cap covers
terrain visibility, occlusion and the terrain fog distance. The saved
option, server view distance, resident chunks and entity distance remain
unchanged. This isolates terrain range on the same machine. It does not
model the cost of changing the server subscription or traversing new chunks.
The first slot loads B meshes. The next three keep the same layout.
Stopping the profile removes the cap and returns to normal camera control.
Compare F−B separately at each radius. Use B6/F7, B15/F14, B21/F22
and B24/F23 to count each F once. A positive planning delta favours the cache.

Run the two manual walks as described above, at normal distance. Send the
four profiles and client log together. Check the effective VP, applied
terrain radius, mesh layouts and reuse policy before comparing.

### GPU and buffer evidence

The HWVP probe counts index buffer creation, reuse and single-range draws
separately. It requests a D3D9 timestamp sample every 31 frames while
profiling, with at most one outstanding set. Reads use no flush and never
wait. Late, incomplete, disjoint or invalid intervals are discarded.
Missing driver support leaves CPU and wall-clock measurements usable.
The command-stream intervals for Solid, TS and the frame before Present
can include gaps in CPU submission and overlap CPU work. They cannot
establish GPU utilisation by themselves. Compare them with CPU, Present,
buffer uploads, world changes and frame tails before choosing a policy.
See Microsoft's [D3D9 performance guidance](https://learn.microsoft.com/en-us/windows/win32/direct3d9/performance-optimizations)
on batching, static buffers and vertex processing.

### GeForce 310M results with ad286e4428

In both automatic captures all 24 slots completed. The two server walks
shared 145 seconds of complete blocks. Main here means the A policy in
the same build. DX9 CPU covers the render thread through encode, before
Present. Percentiles are medians of five-second window percentiles.

| B minus A | FPS | Frame ms | DX9 CPU ms | p95 ms | GPU interval before Present ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Warehouse | +2.13% | −0.245 | +0.143 | −0.123 | −0.268 |
| Mall | +1.58% | −0.130 | +0.187 | +0.186 | −0.228 |
| Walk | −0.45% | +0.047 | +0.329 | +0.515 | −0.086 |

B had lower mean frame time in all eight automatic pairs, although its
measured DX9 CPU time rose in six. On the warehouse server the slow A17
window inflated one difference to 1.743 ms. The other three differences
still favoured B by 0.166–0.289 ms. On the walk B had 422 additional
section conversions and 98 MiB more mesh traffic. Treat it as one
uncontrolled comparison. B submitted about 385, 304 and 269 more TS
draws per frame respectively while sending fewer vertices. The data do
not isolate the cause of the CPU increase. Keep B as the HWVP candidate
while testing further changes. No corresponding change to SWVP.

| Terrain radius | Warehouse hits | Warehouse F−B plan ms | Mall hits | Mall F−B plan ms |
| --- | ---: | ---: | ---: | ---: |
| 9 | 28.5% | +0.054 | 46.9% | +0.033 |
| 2 | 92.1% | +0.054 | 81.8% | +0.041 |

All eight independent planning differences favoured reuse. There was
little consistent change in total frame time. Keep the HWVP plan cache
at both radii. The two-chunk control preserved the server subscription.

## HWVP follow-up

### Short plane comparison

Run `/profiler start client terrain_planes` in the two usual locations
on the 310M. It lasts 280 s. Each of the six permutations of B, D and E
runs once. Time zero starts the only forced reload before measurement.
Each arm gets 5 s to settle and 10 s of measured motion. The first arm
receives an additional 10 s before this sequence. The camera repeats
the same ten-second cycle for every measured arm. All three modes use
the same spatial TS and meshes containing face bands. B ignores those
bands. Swapping modes invalidates the plan. Compare D−B and E−B locally
within each triple, then report the six signs and median differences.
Require two complete five-second blocks, matching settings, camera motion
and valid layouts. Check recorded entity counts, weather vertices,
rain and thunder, section uploads, device resets and hidden frames.
Report contaminated triples explicitly. A local disturbance need not
invalidate the other triples.

The earlier warehouse D and E results used only two controls. D saved
1.633 and 0.373 ms, E saved 1.555 and 0.521 ms. Both comparisons shared
the same abnormally slow B8. Neither gave a clear frame win in the mall.
The new implementation stores the six direction thresholds in each
section stamp, looks up face bands only when emitting packets on a miss,
and reuses the previous trim count on a hit. A threshold change can force
a conservative miss even when that section has no face at the threshold.

### Presentation and camera cadence

A 14.727 s ordinary mall capture contained 1,812 frame samples. The
combined EndScene and Present span averaged 0.612 ms. In the automatic
two-chunk mall windows, all 18,751 measured pose transitions changed
angle and position. These recordings contain no display timestamps.

Run `/profiler start client dx9_pacing` in the problem view. For the
first 20 s pan slowly by hand, returning to the original aim. Leave
the controls alone for two 20 s automatic ±10° yaw sweeps, first at the
normal terrain distance and then at two chunks. This test leaves meshes,
server distance, camera position, VSync and swap chain settings alone.
The renderer removes the temporary yaw offset and radius limit on stop.

In `DX9 pacing sample` each marker covers the preceding interval. The
initial `prime` marker has no frames. Preserve the order of the records
in `trace`. Each comma-separated tuple contains the following fields.

1. Microseconds since the last successful Present return, zero on startup.
2. Microseconds inside the Present call.
3. Microseconds closing the scene before the queries and Present.
4. A bit mask. Bit 0 means a previous view exists. Bits 1–4 flag a
   changed camera position, view angles, world tick and tick fraction.
5. Angular step in ten-thousandths of a degree.

The `done` tuples contain the sampled pre-Present GPU event's frame index,
age in frames at the first observed completion and elapsed microseconds
at that poll. There is at most one outstanding event. No poll flushes the
driver. Keep the existing five-second GPU intervals separate. A pending
event alone cannot demonstrate a missed display refresh.

Record the DWM sample cost and state. Only interpret per-window deltas
after the two initial calls, with active composition and supported
counters. A global reading describes the desktop. Older Windows setups
can have composition disabled. If the counters are unavailable or stale,
a successful return cannot establish displayed FPS. For unresolved cases
see the [DX9 presentation notes](legacy-d3d9-perf.md#investigating-dx9-presentation-separately)
on tracing display events.

### HWVP plane results and presentation follow-up

The GeForce 310M completed all six local B/D/E triples at each location,
nine chunks, with no weather, hidden frames or changes to the reset counter.
These are medians of *paired differences*. B already has spatial TS.
This test contains no main arm.

| Location | Arm vs B | FPS | Faster triples | Solid GPU interval | CPU elapsed planning |
| --- | --- | ---: | ---: | ---: | ---: |
| Mall | D | +2.26% | 6/6 | −0.180 ms | +0.021 ms |
| Mall | E | +2.00% | 6/6 | −0.182 ms | +0.020 ms |
| Warehouse | D | +4.72% | 5/6 | −0.540 ms | +0.077 ms |
| Warehouse | E | +3.28% | 5/6 | −0.483 ms | +0.078 ms |

D cut about 13% and 14% of submitted vertices respectively. Keep D as
the candidate. The warehouse slowed down partway through the fourth
triple. Encode thread CPU time there increased by a paired median of
0.683 ms for D, with considerable scatter. Check CPU-bound hardware
and a direct comparison to main before promoting this combination.

The two matched 20 s pans in the mall covered 159.94° and 160.03°.
The angle changed on every frame. At nine chunks the client returned
from Present 2,307 times, with 108 intervals over 20 ms. At two chunks
it returned 2,701 times with zero such intervals. P99 fell from 30.52
to 8.98 ms even as the mean Present call grew from 1.46 to 2.08 ms.
The longest Present in those 108 intervals was 1.168 ms. Upload time
fell from 1.58 to 0.39 ms per frame, but that capture only sampled
uploads in aggregate. The first two DWM reads were expensive. Exclude
startup from stable comparisons.

All 60 successful DWM readings reported a 100/1 refresh and 100/4
composition rate. The initial probe compared QPC periods exactly and
never got past warmup on this machine. Compare the nominal refresh
ratio and HWND, keep raw counts, and treat a field marked reset as
missing. Composition rate alone does not measure visible game frames.

#### DX9 display and limiter commands

Start in the problem view with the HUD on, VSync off and the maximum FPS
slider at Unlimited. Leave controls alone. A repeating render-only yaw
sweep does not change player input. Note the action bar slot and elapsed
second whenever motion quality changes. Both commands stop automatically.
Use `/profiler stop client` to cancel.

* `/profiler start client dx9_display` runs 13 × 20 s on HWVP. Slots 1–3
  use D3D9 exclusive, 4–6 borderless and 8–10 a normal window. Each
  trio goes through uncapped, VSync, then 100 FPS without VSync.
  Slot 7 repeats 4 at two terrain chunks. Slots 11 and 12 request
  exclusive 60 Hz at the starting resolution without and with VSync
  when advertised. Slot 13 repeats 1. Exclude skipped slots and
  fallbacks. Compare actual backbuffer sizes before comparing costs.
  The trial suppresses idle throttling while the camera moves. Focus,
  battery and mod limits remain effective. F11 ends this trial before
  applying the user toggle.
* `/profiler start client dx9_limit` v2 and v3 ran ten 12 s slots on either VP.
  Leave the display mode fixed. The test drives the camera through a 2 s
  settling turn and two identical 5 s sweeps per slot. It suppresses AFK
  throttling during the pans, respects lower external limits and restores
  the limiter on completion or cancellation. No change to saved settings.
  The order is fixed regardless of the player's pacing preference.

| Slot | FPS setting | Action bar |
| --- | --- | --- |
| 1 | Unlimited | Efficient A |
| 2–4 | 100 | Efficient A, Efficient B, Precise |
| 5–7 | 60 | Efficient A, Efficient B, Precise |
| 8–9 | 200 | Efficient A, Efficient B |
| 10 | 100 | Efficient B repeat |

A (`mode=Original`) uses the original sleeping clock. B (`mode=Efficient`)
uses the same clock and deadlines with the conditional timer request described
below. Precise sleeps and spins at the end. The sample reports whether this
client held a successful 1 ms request at the end of that second
(`timer_requested`). Other applications may also hold requests.
`thread_cpu_ns` covers the entire game thread, including render and
limiter work. Keep this tick-based counter for historical comparisons
only. Use the v3 cycle counters below for comparisons between pacing
modes. Compare actual caps, GPU samples and workload too.

Keep all transition seconds. Compare them separately with the steady
part after five seconds for display and two seconds for limit v2 and v3.
`limits` records successive limiter-end intervals (µs), work from
redraw to limiter start (µs), signed time left to the deadline (ns),
wall time in the limiter (ns), its overshoot estimate (ns) and actual
cap. A wait follows Present and affects the next return interval.
HWVP `work` aligns one-to-one with `trace`. Fields are section upload
µs, encode µs, mesh bytes, VB creation, lock, copy and unlock µs.
The VB times overlap uploads or encode. After a switch, the first frame
is in the limiter trace before GPU and presentation probes are primed.
Inspect the effective chain, interval and display mode in each sample.
Ignore DWM window counters for exclusive presentation.

#### DX9 display and limiter observations on HW3

The i7-640M / 310M at 1366×768 and 100 Hz reported 140.3 and 144.6 FPS in
the two exclusive controls and 99.9 FPS with exclusive VSync. The implicit
chain had `windowed=false`. Borderless without VSync rendered 130.7 FPS
at nine chunks and 156.1 at two. DWM reported 25 window frames displayed
in each steady second of both runs. With borderless VSync that counter
rose from 25 to about 97 over roughly 14 seconds. These counters describe
the compositor and cannot measure physical scanout in exclusive mode.

Limiter v1, 10 steady seconds per row, exclusive with VSync off. Intervals
run from the end of one limiter call to the next. GPU times are sampled.

| 310M | FPS | p95 interval (ms) | Intervals >15 ms | Mean GPU (ms) |
| --- | ---: | ---: | ---: | ---: |
| Unlimited | 147.1 | 9.72 | 0 / 1470 | 6.54 |
| Efficient 100 | 74.6 | 20.01 | 254 / 745 | 6.79 |
| Efficient 200 | 141.4 | 10.60 | 0 / 1413 | 6.64 |
| Precise 100 | 98.9 | 10.05 | 11 / 989 | 6.76 |

With Efficient 100 the 681 positive budgets averaged 2.71 ms and the
limiter took 6.39 ms on those frames. At 200 all 113 positive budgets were
under 0.5 ms and still averaged 5.40 ms in the limiter. That isolates the
final short sleep. On Win7 even a requested 50 µs goes through the standard
library's millisecond Sleep fallback. The exact system tick was not measured.
On N455/GMA3150 no frame needed a wait at 100 or 200. V1 did not test a
60 FPS cap on either GPU.

DX9 Efficient now requests a 1 ms timer period only after a positive wait
finishes at least 1.5 ms late in foreground gameplay. Windows 7 shares this
setting across processes, which may increase power use. Release it on focus
loss, leaving the capped gameplay path, ending the trial or one second of
frames already over budget. A denied request leaves normal sleeping intact.
Check B on hardware before drawing conclusions about savings or wake jitter.

#### Efficient v2 decision and v3 measurement

310M, exclusive 100 Hz, VSync off, i7-640M, 10 steady seconds per slot.
The configured radius was 16, effective server distance 9 and terrain
radius 10. Compare within this capture. Rows use limiter-end intervals.

| Policy | Cap | FPS | p95 ms | p99 ms | Intervals >15 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original | 100 | 74.49 | 20.02 | 20.06 | 253/745 |
| Efficient | 100 | 99.24 | 10.74 | 11.29 | 0/992 |
| Precise | 100 | 98.42 | 10.28 | 17.52 | 14/984 |
| Efficient repeat | 100 | 99.21 | 10.78 | 11.36 | 0/992 |
| Original | 60 | 56.10 | 20.07 | 25.76 | — |
| Efficient | 60 | 59.95 | 17.04 | 17.12 | — |
| Precise | 60 | 50.00 | 20.06 | 20.08 | — |

The two Efficient 100 runs and Efficient 60 held the 1 ms request.
Precise 60 woke over 1.5 ms late on 497 of 500 frames. The 200 cap
remained above the render rate (139.59 original, 144.30 adaptive,
142.58 uncapped). The 310M produced 305 valid GPU intervals across
the steady windows and dropped five. On GMA3150 the adaptive limiter
never needed to wait or request the timer. At 60 the three runs gave
49.33, 49.23 and 49.42 FPS. Keep Efficient as the default and retain
the player's choice of Precise.

There is no reliable CPU saving estimate in v2. GetThreadTimes advanced
in 15.6001 ms steps. At 100 it suggested 59.9% and 58.4% of a single
logical processor for Efficient and 22.9% for Precise. Even the separate
encode counter in one five-second block at 200 FPS recorded 2059 ms
of CPU inside only 1877 ms elapsed. Periodic waits and tick accounting
can bias comparisons. The general frame CPU gauge also ends before
the limiter. Neither reading measures the cost of spinning in isolation.

V3 preserves the schedule and adds QueryThreadCycleTime. Per second,
`thread_cycles` covers the whole game thread, `limit_cycles` sums
the limiter calls and `limit_cycle_frames` counts valid pairs. Check
coverage against `count`. The uncapped stage includes probe overhead.
`spin_ns` is wall time from the first spin until Precise finishes and
`spin_frames` counts frames with a spin. Preemption can extend that time.
For terrain blocks, `thread_cycles` spans the measured block while
`encode_cycles` and `encode_cycle_frames` cover submission before Present.
A missing block counter is −1. Compare cycles per second and per valid
frame on the same device under matching load and power settings. Clock
rates may vary. Avoid converting cycles to milliseconds or watts.

#### HWVP walk regression check

The first 310M v3 walk covered 29 matched five-second blocks. B was
faster in 15, slower in 14. Both crossed 46 section boundaries.
A covered 745.25 blocks and B 739.35. The first 140 s gave 95.62 and
95.49 FPS. The full 145 s gave 94.77 and 94.35 FPS. Keep that final
block in the result. It had 58 vs 100 synchronous section conversions
and 22.49 MiB of extra uploads in B. Over the whole route both staged
7281 conversions, while the synchronous counts were 1692 and 2114.
Frames over 50 ms numbered five and two. One pair cannot establish
a repeatable slowdown or exclude one under streaming load.

Repeat the two manual walk commands above on the 310M, in true exclusive
with VSync off and unlimited FPS. Use the same starting position, radius,
route, direction and speed. Match by both elapsed time and distance.
Keep normal streaming active and examine totals before stratifying
frames by upload size, synchronous conversions and changes in population.

Measured HWVP walks now write `DX9 walk frames` marks in the profile only.
Join by arm and five-second block end, concatenate parts in order. Compare
the row count to the block's n. Each semicolon-separated row contains
the following comma-separated fields in order.

1. Interval in µs between successive frame completions at the game
   profiler, accumulated distance in this block in mm (one block = 1 m)
   and current entity count.
2. Render count and hidden count. Flag rows without exactly one visible
   render. The interval ends on the current frame, whereas the original
   frame graph uses the previous start-to-start interval.
3. Upload µs, mesh bytes, staged conversion count, synchronous conversion
   count and synchronous conversion µs. The last value overlaps uploads.
4. Encode µs, Present µs, total draws, TS draws, TS vertices, valid encode
   cycle pairs and raw encode cycles.

The optional `/profiler start client terrain_hwvp` comparison runs on HWVP
only, for nine minutes. Each permutation of A (main terrain), B (current)
and D (face planes with spatial TS) runs once. Every 30 s slot gets a full
reload, 20 s warmup and 10 s sweep at the selected terrain distance.
Inspect rebuilds and reject unsettled windows before comparing each triple.
This comparison does not replace the manual streaming route.
