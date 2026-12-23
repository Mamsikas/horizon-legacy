# DX9 translucent terrain trial

## HWVP A/B/C/D on the Radeon HD 4570

### Radeon v8 results

The two v8 captures on the Athlon II M320 and Radeon HD 4570
(8a9e91653d, warehouse first) contained 128 complete measured blocks.
No stale sections, dropped blocks, focus loss, cap, VSync, rain,
in-measurement resets or frames over 50 ms. The measured blocks contain
47,509 frames. Aggregate FPS uses total frames and measured wall time.
The p95 column is the median of 16 five-second block p95s per arm.
Packing costs use total packing time divided by all packed vertices.

| Scene | v8 arm | FPS | Frame ms | p95 ms | Game thread Mcycles/frame | Pack ns/vertex | Upload ms/frame |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warehouse | A | 68.08 | 14.689 | 20.694 | 27.738 | 57.75 | 0.340 |
| Warehouse | B | 67.43 | 14.830 | 20.695 | 27.962 | 58.44 | 0.388 |
| Warehouse | C | 67.94 | 14.720 | 20.429 | 27.809 | 21.47 | 0.317 |
| Warehouse | D | 69.44 | 14.400 | 20.079 | 27.426 | 21.79 | 0.235 |
| Mall | A | 78.76 | 12.696 | 18.444 | 25.939 | 65.31 | 1.935 |
| Mall | B | 77.15 | 12.962 | 18.076 | 26.312 | 65.72 | 2.034 |
| Mall | C | 80.27 | 12.458 | 17.068 | 25.332 | 32.89 | 1.685 |
| Mall | D | 84.80 | 11.793 | 15.742 | 23.994 | 33.12 | 1.176 |

D beat A in every local group. Warehouse changes were +5.23%, +1.25%,
+0.95% and +0.71% (+2.00% aggregate, +1.10% paired median). The arms
received between 1,031 and 1,319 synchronous updates. Mall changes were
+6.33%, +9.20%, +8.42% and +6.75% (+7.66% aggregate), with 565 entities
and 7,213–7,250 synchronous updates per arm. Whole-thread cycles per frame
fell 1.12% and 7.50% respectively. DX9 encoding cycles per frame stayed
within 0.3% of A in both scenes.

Mall C gained 4.04% FPS over B. This tests the entire new encoder, including
the early rejection of incompatible Compact layouts. Both client targets
already enable SSE3. The vector operations used by the encoder require
SSE2. D gained another 5.64% over C. The two shared-buffer steps each
avoided copying 1,510 MiB of CPU data in 80 s. GPU mesh uploads were
1,670 MiB in A and 1,668 MiB in D. The draw order was unchanged from B.

Relative to A, D still spent about 0.08 ms/frame more on translucent
submission in both scenes. Sampled GPU TS intervals fell from 0.512 to
0.436 ms at the warehouse and 0.891 to 0.676 ms in the mall. The GPU
returned 690 and 811 samples across all arms with 7 and 10 lost.
Median reload times fell from 8.31 to 8.10 s and 6.49 to 5.49 s.
The v9 candidate uses D for both ordinary hardware VP play and
[the final comparison](legacy-d3d9-solid.md#terrain-v9). A real Walk
is still needed to evaluate streaming and frame tails.

### Encoder comparison (v8)

Run `/profiler start client ts_hwvp` once at the usual mall viewpoint
and once at the warehouse on the M320 / Radeon HD 4570. The FOV was **70**
in both the v6 and v7 Radeon recordings. Keep nine chunks, FOV 70, fog on,
1366×768, 32-bit colour, exclusive fullscreen at 60 Hz, VSync and Battery
Mode off, unlimited FPS. Start in the usual direction with at least 1.5
blocks clear on either side and leave the camera alone. Keep focus. Each
capture takes 10 min 40 s. Save the two location-labelled client profiles
and the log. The trial restores the regular settings and camera on completion
or cancellation. The v8 build retained the earlier defaults outside the trial.

| Arm | `ts_mode` | What changes |
| --- | --- | --- |
| A | 2 | Page-order terrain control from main at ae1211cb0b |
| B | 3 | Exact plan reuse (v7 C) with the existing scalar encoder |
| C | 4 | B plus bit-exact SSE2 terrain vertex packing |
| D | 5 | C plus sharing the packed data during synchronous uploads |

All arms keep Fine Solid. B, C and D submit the same spatial order through
the shared quad index buffer. C and D use the same packing on worker and
render threads. A failed narrowing check selects the wider format for the
whole mesh. As in the scalar path, a vertex can require 28 or 32 bytes.
D shares the immutable packed buffer with the pending CPU shadow when
compression is deferred. A synchronous replacement fitting one page can
upload directly from the same buffer. Device loss, residency, revision
and budget checks still apply. Multi-page sections keep the page splitter.
The worker still groups new arrivals across sections.

The schedule is unchanged from v7 below. Compare B−A, C−B, D−C and
C/D against A within each group. Keep reloads separate from the moving
camera measurements. Check the v8 suite marker, active modes, absence of
stale sections, equal camera sweeps and graphics settings.

* `pack_calls`, `pack_ns` and `pack_bytes` cover installed HWVP terrain
  conversions with the hardware pipeline enabled, including worker jobs.
  `pack_fast` counts calls selecting the new encoder. Non-SSE2 targets keep
  the scalar fallback. Check the build architecture and actual VS2 support.
* `pack20`, `pack28` and `pack32` count vertices by stride. The sum of
  each count times its stride must equal `pack_bytes`. Compare pack time
  per vertex as well as total frame cost and encode cycles.
* `shadow_saved` and `page_saved` count bytes of CPU copies avoided at two
  different steps. The same payload can contribute to both. GPU transfers
  still happen. Compare `sync_ns`, `upload_ns`, the mesh spans and frame
  tails. The nested counters overlap.

### Radeon v7 results

Both captures at b69613fa11 had 16 complete slots and 64 measured blocks
each. No missed blocks, stale sections, weather, cap, focus loss or resets
during measurement. A is the main terrain policy in this executable.
FPS uses total frames divided by total measured wall time (about 80 s
per arm). The p95 column is the median of the five-second block p95s.

| Location | v7 arm | FPS | Frame ms | p95 ms | TS plan µs/update | TS submission ms/frame | TS draws/frame |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Warehouse | A | 69.08 | 14.475 | 20.214 | 18.2 | 0.420 | 162 |
| Warehouse | B | 68.29 | 14.644 | 20.268 | 139.7 | 0.535 | 493 |
| Warehouse | C | 69.31 | 14.429 | 20.000 | 24.2 | 0.510 | 493 |
| Warehouse | D | 68.55 | 14.588 | 19.988 | 22.1 | 0.587 | 323 |
| Mall | A | 82.48 | 12.124 | 16.809 | 39.4 | 0.409 | 122 |
| Mall | B | 78.91 | 12.673 | 18.360 | 262.3 | 0.522 | 390 |
| Mall | C | 80.70 | 12.391 | 17.452 | 45.2 | 0.514 | 390 |
| Mall | D | 79.83 | 12.527 | 17.751 | 46.1 | 0.549 | 183 |

Mall C reused 5,388 of 5,468 plans. Compared with B, synchronous TS plan
time fell from 0.227 to 0.038 ms/frame. C gained 2.27% FPS over B and
remained 2.16% behind A. All four local groups agreed on both directions.
The hardware TS interval fell from 0.890 ms in A to 0.680 ms in C. GPU
intervals are sparse samples of the command stream and can include stalls.
Game thread cycles per frame rose 1.36% in C against A. Mesh packing and
CPU shadow preparation still cost C 0.609 and 0.185 ms/frame in the mall.

Warehouse C reused 927 of 944 plans. C landed 0.32% ahead of A with
a mixed sign across groups. B had 1,200 synchronous TS plans and A had
1,242. Variation in server updates makes the small FPS difference inconclusive.
During mall reloads fresh worker plans still took 218 µs in C vs 39 µs in A.
These measurements do not establish the effect on a streaming walk.

Ordered index batches in D reduced draw count and sampled GPU TS intervals.
Submission took longer than C in all eight group comparisons and aggregate
FPS fell by about 1.1% in both scenes. Creating the index buffers accounted
for only 0.008 ms/frame in the mall and 0.004 ms/frame at the warehouse.
The counters cannot isolate driver costs per bind. The v8 trial removes
this batching path.

### Historical v7 protocol

In the v6 trial on the Athlon II M320, spatial TS reduced the sampled
GPU interval but cost 2.65% FPS in the mall and 1.43% at the warehouse
(total throughput). The mall recorded 7,062 vs 7,051 synchronous
conversions. Across four local pairs the atlas stage, which includes
building the spatial plan, took 170–184 µs more per synchronous conversion.
The separate translucent pass took 0.051 ms more per frame in the mall and
0.088 ms more at the warehouse (paired medians).

The v7 schedule is `ABDC BCAD CDBA DACB`. Each of four local groups
contains every arm once. Each arm occupies each position once. Every
40 s slot starts with a full mesh reload. After 20 s of warmup two complete
10 s turns with sideways motion are measured, split into four 5 s blocks.
Each capture takes 10 min 40 s. All arms keep the same Fine HWVP Solid,
Entity path, presentation and graphics settings.

| Arm | TS mode | What changes |
| --- | --- | --- |
| A | Pages (2) | Terrain control from main at ae1211cb0b, including page ordering and honey handling |
| B | Spatial (1) | Existing HWVP default, spatial partition without extra view clipping |
| C | Reuse (3) | B with reusable build scratch and exact plan reuse on resident edits |
| D | Batch (4) | C with an ordered index buffer for compatible ranges |

C reuses a plan only after matching each atlas page length and every
component of every vertex position bit for bit in input order. It copies
the new vertices in the recorded permutation, rebases offsets when Solid
changes length and invalidates the eye-dependent ranges. Geometry edits
take the ordinary spatial builder. The first replacement can populate
the metadata. Streaming jobs, single sheets and plans outside 8–4,096
quads keep no replay data. The 4 MiB budget only limits extra metadata.

D walks the already ordered output of C. It joins consecutive runs with
the same atlas page inside a single resident slice, preserving even the
order within a page. It requires at least two source ranges per group
on average. Reuse requires identical ordered ranges and current buffer
placement. Unsupported spans or index allocation failure fall back to C
before submitting any part of a batch. A is a performance baseline.
Use B as the visual reference for C and D.

### Reading v7 profiles

Compare B−A, C−B, D−C and the candidates against A in each local group.
Retain all paired differences and their medians. Compute aggregate FPS
from frame and wall totals. Check for four complete blocks per slot,
correct modes, stale sections, reload delays, caps, focus, weather,
population, camera motion, resets and GPU counter coverage as in
[the terrain protocol](legacy-d3d9-solid.md#terrain-v9). Do not combine
warmup rebuilds with steady-state uploads.

* `ts_plans`, `ts_quads` and `ts_plan_ns` cover the packing of nonempty
  transparent inputs after atlas mapping, including building or validating
  the order and copying vertices. They cover installed worker and synchronous
  conversions. `ts_sync_plans` and `ts_sync_ns` isolate the synchronous
  subset. These times overlap conversion and upload counters.
* `ts_checked` counts comparisons against stored geometry. `ts_reused`,
  `ts_reused_quads` and `ts_reused_ns` describe the exact hits. Compare
  total synchronous cost per update and per frame, including misses.
* `ts_batch_builds`, `ts_batch_hits`, `ts_batch_bytes` and
  `ts_batch_saved` count new buffers, reuse, uploaded bytes and saved calls.
  `ts_batch_fallback` counts failed packing or creation attempts.
  `ts_batch_build_ns` includes those attempts. Check against `ts_ranges`,
  `ts_draws`, `ts_vertices`, encode cycles, GPU intervals and frame tails.
  Index creation time is already part of the translucent pass.
* Inventory records `ts_mode`, `ts_replay_bytes`, `ts_batch_cpu` and
  `ts_batch_ib` at the warmup snapshot. Compare captures from the same scene.
  Neither equal vertex totals nor fewer draw calls alone establish accuracy.

## TS1 results on the GMA3150

TS1 was the reference for the TS2 experiment. All four client captures have six
marked slots, three per implementation. Each slot supplied 70 seconds of complete
render-thread blocks after warmup. TS below is the median of the three slot means
in ms/frame. FPS is total frames divided by measured seconds.

| Capture | 0.1 TS | TS1 TS | 0.1 FPS | TS1 FPS |
| --- | ---: | ---: | ---: | ---: |
| TS1_1 | 6.781 | 5.321 | 44.31 | 47.40 |
| TS1_2 | 6.916 | 5.353 | 44.01 | 47.12 |
| TS1_3 | 6.679 | 5.402 | 44.68 | 47.18 |
| TS1_server (client on the control server) | 1.255 | 1.261 | 15.72 | 15.67 |

Across the nine test-world slots per arm, median TS fell from 6.828 to 5.353
ms/frame and throughput rose from 44.34 to 47.23 FPS. The control scene spent
about 21 ms/frame in Solid and 16.5 ms/frame drawing entities. The player
reported improved water and ice ordering and some remaining honey/slime artifacts.

## TS2 standing results on the GMA3150

The original TS2 capture build compared TS1 (A) with TS2 (B) in six 100-second
slots. All 24 slots supplied 70 seconds of complete measured render blocks.

| Capture | TS1 TS ms/frame | TS2 TS ms/frame | TS1 FPS | TS2 FPS |
| --- | ---: | ---: | ---: | ---: |
| TS2_1 | 5.789 | 5.211 | 44.40 | 45.58 |
| TS2_2 | 5.675 | 5.185 | 44.98 | 46.22 |
| TS2_3 | 5.695 | 5.161 | 44.74 | 45.42 |
| TS2_server | 1.214 | 1.189 | 14.60 | 14.66 |

The test-world median over nine slots per arm was 5.705 to 5.195 ms/frame.
Across the same windows throughput rose from 44.70 to 45.74 FPS. All sampled
test-world frames had 70 to 58 draws, 65 to 53 binds and 14,056 to 11,592
submitted vertices. The control had 25 to 24 draws, 9 binds in both arms and
1,388 to 1,292 vertices. These captures contain total pass wall time and
work counts. They cannot isolate order-cache or view-trim timings.

## TS2 moving-camera results on the GMA3150

TS2 is the baseline for future experiments on software VP. Existing `ts2_*`
commands retain TS1 as A and TS2 as B so these comparisons can be repeated.
The three `tst` captures recorded the turn route. The `tss` capture recorded
the strafe route. Every slot supplied 50 seconds of complete render blocks
with detailed timing disabled. TS is the median of slot means. FPS is total
frames divided by total measured seconds within each route and arm.

| Route | Slots per arm | TS1 ms/frame | TS2 ms/frame | TS1 FPS | TS2 FPS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Turn in place | 9 | 6.236 | 5.867 | 42.67 | 43.67 |
| Turn and strafe | 3 | 6.443 | 6.249 | 46.79 | 47.39 |

The separate instrumented windows show what movement exercised. The table
counts per-section rebuilds across all sampled TS2 frames on each route.
Times are amortized per sampled frame. Preparation includes both rebuild
timers, cached range lookups and instrumentation.

| TS2 route | Sampled frames | Order rebuilds | View-trim rebuilds | Preparation ms/frame (% of pass) | View trim ms/frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| Turn in place | 1,122 | 0 | 13,761 | 0.151 (2.52%) | 0.079 |
| Turn and strafe | 408 | 1 | 4,310 | 0.132 (2.08%) | 0.069 |

The single sampled TS2 section order rebuild took 6.775 µs. Shared
visible-section sorting and mesh construction occur outside these timers.
On the turn route TS1 averaged 71.7 draws and 13,858 vertices per sampled
frame and TS2 averaged 61.2 and 12,337. On the strafe route those figures
were 66.6 and 13,073 for TS1 and 59.4 and 12,153 for TS2. The observed
resident view-index footprint for TS2 across both routes was 17.5–18.2 KiB.
Both routes exercised the new view tests thousands of times. A sustained
walk through section boundaries or frequent mesh replacement remains a
separate workload. The strafe capture gives little evidence about the cost
of rebuilding many section orders in the same frame.

## TS2 camera trials

Use the same DX9 settings and starting view. Each command runs for ten minutes,
compares TS1 against the same TS2 implementation, and records three slots per
arm in AB, BA, AB order. TS2 is the software-VP test build's normal play path.

- `/profiler start client ts2_turn` sweeps the render camera ±55° horizontally
  and ±6° vertically. The position stays fixed. This isolates repeated
  view clipping while each section can reuse its eye-dependent draw order.
- `/profiler start client ts2_strafe` repeats those angles and shifts the
  camera up to 1.5 blocks to either side of the starting view. Use a place
  with 1.5 blocks of clear space to each side. This exercises eye-dependent
  ordering too. The render-camera offset does not involve player physics,
  network movement, collision or a chunk traversal.
- `/profiler start client ts2_ab` is the stationary counterpart.
  `/profiler start client ts_ab` retains the 0.1 versus TS1 experiment.

The camera offset follows a ten-second wall-clock cycle in every slot. Leave
mouse and movement keys alone. The offset applies to the ordinary camera each
frame. A completed run, an early `/profiler stop client` or leaving the world
restores normal viewing. Neither player coordinates nor network look angles are
set by the trial. The primary comparison is three turn captures at the prior
test-world view and one at the prior control-server view. Use a separate strafe
capture to examine position changes.

After each section reload, wait at least 25 seconds and for the queues to drain.
The TS2 commands then collect detail for 20 seconds (two complete camera cycles),
sampling every seventh rendered frame. Afterward the detailed timers are off for
the rest of the slot. Only whole five-second blocks in this final phase contribute
to the primary FPS and TS wall-time comparison. The existing once-per-five-second
work snapshots are preserved. For moving views the more frequent detail samples
also report submitted draws and vertices per sampled frame.

The log and the local `.hzperf` in `reports/` include the arm and phase. Analyze
with `cargo run -p horizon-perf --example dx9_ts -- FILE.hzperf`.

- **Order rebuild** times the traversal and regeneration of a section's ordered
  ranges on an eye-cache miss. A cache hit contributes zero to this metric.
- **View trim rebuild** times group rejection and writing the clipped ranges
  after the spatial order is available.
- **Range preparation** includes both rebuilds, cached lookups and timing
  overhead. The percentages use summed pass wall time on the very same sampled
  frames. These clocks include any scheduling delay. The shared visible-section
  sort takes place in the earlier visibility pass.
- **Plan construction** reports the sum of recorded section-local partitioning,
  ordering and vertex packing at mesh conversion for the currently resident
  timed plans. View-index construction is reported separately. These build
  durations are outside the translucent draw pass. The clip-byte snapshot
  counts the view-index object and group bounds. Older captures also counted
  the clipped ranges formerly retained by each section.
- The median of the one-second frame-time p95 readings describes typical slower
  frames during the clean phase. The whole-capture frame quantile cannot be
  reconstructed from one-second percentiles.

On hardware VP the TS2 path uses the TS1 submission. Rotation and camera
translation should be compared within the same machine and route.

## TS2 range trimming

On software VP, mesh conversion indexes the exact TS1 output in up to 64
bounding boxes per section, with at least 16 quads per full group. Small sections
keep the TS1 path. Each frame, the renderer tests the ends of each existing
draw against the padded camera frustum. It shortens or omits a range only when
the entire corresponding group is outside. An invisible hole inside a draw stays
in the range. This preserves the order of every onscreen triangle and bounds the
number of draws by TS1. All sections share one scratch buffer for trimmed
ranges. The previous exact-view cache was removed. A section can still reuse
its spatial order while the camera moves within the same plane intervals.
Replacing its mesh also replaces its order and bounds. The measurements above
predate this storage change.

In the CPU test of a 16×16 double-sided sheet, a view covering four strips
submits 256 vertices in one draw versus 1,024 in one draw for TS1. This
measures the input to software vertex processing. The standing hardware measurements are reported above.

## Mesh and draw plan

Mesh conversion selects up to three levels of axis-aligned separating planes.
Each cut must leave every quad wholly behind it, on it, or in front of it.
When the eye crosses a cut, the two sides exchange draw order. Small or multi-page
groups can also peel outward faces on the boundary of their convex bounding box.
Those faces can follow everything inside the box for any eye position. Leaves group
parallel faces by winding and order them by signed plane depth. This also
orders parallel layers on different atlas pages. A fragmented leaf can group
by page to limit texture switches. Nonplanar and mixed-winding quads remain
eligible from both sides. Intersections and nonparallel faces within a leaf
can still show approximate ordering.

For axis-aligned faces the far-to-near visible portion of a run is a prefix.
The remaining faces already face away under the DX9 rasterizer's cull mode.
The CPU stores one threshold per distinct plane and caches the draw ranges
inside a camera-coordinate box bounded by the next ordering or facing change.
Single-page coplanar sheets bypass the partition builder and quad sort.
Consecutive same-page ranges can bridge up to 32 proven back-facing vertices
when the driver can discard them in a single draw. Turning in place reuses the same plan.
The vertex attributes, shared index buffer, reverse depth test, alpha blend
and section storage/eviction paths are preserved. Some mixed sections need
more draw calls. The A/B measures this tradeoff on the actual driver.

## TS1 evidence before hardware testing

The supplied **0.1ts.hzperf** is an ordinary client capture on an Atom N455.
It recorded 26,690 frames in 600.004 seconds (44.48 FPS). Render-thread
wall means were 18.40 ms for the renderer, 7.84 ms for Solid, 6.83 ms for
translucent terrain, and 0.035 ms for the entities draw interval.

The host test intersects actual DX9 triangles with rays from 64 viewpoints
per synthetic scene. It checks the full multiset of front-facing hits and
counts rays with at least one reversed pair of differently labelled surfaces.

| Scene | Rays | Inverted (A) | Inverted (B) | Mean draws A / B |
| --- | ---: | ---: | ---: | ---: |
| Water under ice | 3,520 | 1,281 | 0 | 1 / 1.00 |
| Row of nested honey shells | 3,520 | 1,029 | 149 | 1 / 1.53 |
| Sloping water extending past ice | 3,520 | 713 | 0 | 2 / 2.00 |
| Slime, honey and ice with separate inset atlas page | 3,520 | 2,015 | 0 | 2 / 4.53 |

For a 16×16 flat double-sided water sheet, A submits 2,048 vertices and B
submits 1,024 from either side, each in one draw when resident in one VB.
These are geometry and ordering checks. The TS1 hardware run is reported above.
