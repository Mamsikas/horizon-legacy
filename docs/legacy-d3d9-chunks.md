# TZ 6 · DX9 server walks

## Walk 27 · Repeated synchronous uploads on HWVP

Use the 310M at nine chunks. Both executables include the Walk 26 candidate.
The control is `horizon-client-win7-x64-A-chunks`. The experimental build is
`horizon-client-win7-x64-B-edit`. Use a fresh process for each executable,
the same approach to the start, and the same order of locations within it.

1. Let the start settle for about 30 seconds. Run `/profiler start client walk`,
   stand still for 10 s, walk the usual route with its normal pause, wait
   10 s at the end and run `/profiler stop`.
2. At the warehouse and then the mall run `/profiler start client scene`.
   Leave the camera alone for 120 s each time. Keep the three profiles
   and client log per executable. No separate camera movement is required.

B changes only consecutive direct uploads of the same HWVP section. The
first direct page uses the ordinary buffer. When its only slice retires,
a subsequent single-page edit can use an exact-sized dynamic buffer. Later
replacements with matching layout and vertex count can discard and refill
that buffer. A changed size needs a new allocation. New logical arena IDs
keep revisions separate. No extra pool, delayed visible edits or geometry
changes. Device loss follows the usual recovery path. Other dynamic upload
errors retry the static path and disable dynamic edits on that device.

Schema 27 records `variant=chunks|edit` and the same two commands and scene
phases as Walk 26. Both builds report eligible uploads and bytes, matching
sizes, total time, lock time and largest eligible lock. Check dynamic writes,
actual reuses, bytes rewritten on reused buffers, lock time on reuse, retries
and live dynamic bytes. Reuse still writes the entire payload. Live bytes
exclude hidden driver allocations. Check RSS, Present, CPU cycles, section
delivery and late frames as well as Lock. Compare the complete route and
[620,700) separately. Faster locks alone do not qualify a change for release.

### Walk 26 retest on January 2

Main → candidate at two chunks on GMA and nine on 310M. Both laptops ran
main first. Use the Walk 19 paired background filter and match active
scene phases or moving distance. Lows are 1000 divided by the mean frame
time in ms of the slowest 1% or 0.1%. RSS is the maximum process sample
over the entire recording, in MiB.

| Device / scene | FPS | 1% low | 0.1% low | p99 ms | Frames >50 ms | RSS |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| GMA warehouse | 24.96 → 26.06 | 16.44 → 17.91 | 11.72 → 14.92 | 53.66 → 51.61 | 148 → 51 | 544 → 533 |
| 310M Walk | 105.31 → 106.57 | 38.68 → 45.17 | 16.64 → 30.41 | 19.13 → 18.70 | 9 → 2 | 1047 → 1244 |
| 310M warehouse | 88.55 → 98.26 | 39.52 → 46.94 | 27.08 → 36.41 | 22.40 → 18.19 | 0 → 0 | 1243 → 1208 |
| 310M mall | 106.81 → 115.88 | 37.52 → 41.83 | 26.42 → 28.78 | 22.70 → 17.93 | 1 → 1 | 936 → 993 |

Without a preceding Walk the GMA warehouse no longer showed the earlier
static HUD split. Keep checking scene history. On 310M compare [0,747)
excluding [7,25) and [378,392) on both sides. Each installed 7,105 staged
sections. Mean ready-to-install latency fell from 33.30 to 21.62 ms and
deliveries over 100 ms fell from 24 to 5.

In [620,700) the 310M p99 rose from 19.51 to 21.68 ms, after 20.02 to
26.92 ms on December 30. Frames above 25 ms rose from 3 to 8 on the
retest. Seven of the eight included over 10 ms in synchronous VB locks.
Direct calls were 104 and 102, writes 44.6 and 45.7 MiB and cumulative
lock times 68 and 326 ms. This identifies a wait site. Driver scheduling
and reuse eligibility require a separate comparison.

## Walk 26 · Full comparison against main

This section and earlier experiments are archived. The x64 artifacts were
`horizon-client-win7-x64-A-main` and `horizon-client-win7-x64-B-chunks`.
Both share the instrumentation and DX9 updates from main at `20ff77e4c8`
(including entity overdraw, live settings and clouds). A selects the
main algorithms, B selects the TZ 6 candidate. Neither is a release build.
The choice is compiled into each executable. The profiler starts a new
measurement window without changing policy, rebuilding the atlas, clearing
resident geometry or giving workers a second quota.

| B policy | Software VP | Hardware VP |
| --- | --- | --- |
| Publish ready sections individually, fuse conversion, retain encoded geometry with pressure relief, lossless block decode where supported | Yes | Yes |
| Keep recently hidden VB data within budget, group and stream atlas updates, clip pixel updates by row, prepare Unihex during DX9 menu loading | Yes | Yes |
| Credit completed input bytes early, collect Solid bounds while copying, skip exact repeats, feed the idle worker after timed admission | Yes | No |
| Coalesce out-of-view GPU writes and use a memory-aware index page pool | No | Yes |
| Direct VB DISCARD experiment or post-encode equality scan | No | No |

The initial 8 MiB / 64 job staging limits are shared. Retained CPU geometry
has a separate 48 MiB ceiling in B and falls back to compression. The hidden
VB allowance is bounded by both the mesh budget and pressure. The index pool
depends on the adapter and memory headroom. Record actual limits at startup.
The tested distances do not establish capacity at 32 chunks.

Use the same settings, resources, location, initial view, route and order
of scenes in both clients. Start each Walk from a fresh process, approach
the start the same way and allow about 30 seconds to settle. Keep logs
with their profiles. Run each cell once per executable.

| Machine | Distance | Manual | Automatic |
| --- | --- | --- | --- |
| GMA3150 | 2 | Server Walk | Warehouse, mall, Solid world |
| 310M and HD 4570 | 9 | Server Walk | Warehouse, mall |

- `/profiler start client walk` records 10 s still, the usual manual
  route with the usual pause, then 10 s still. End with `/profiler stop`.
- `/profiler start client scene` needs no input and saves at 120 s.
  Stand in the chosen view. The client renders 5 s of warmup, three cycles
  of 15 s still, 15 s smooth 360 degree yaw and 5 s quick turns, then 10 s
  in the original view. It never moves the player or sends synthetic yaw.
  Stopping early removes the render offset immediately.

Schema 26 identifies `variant=main|chunks` separately from `arm=walk|scene`.
There are 45 client fields and 308 DX9 fields per frame. Client field
`scene_phase` is 0 for Walk, 1 for warmup, 2/5/8 still, 3/6/9 smooth,
4/7/10 quick and 11 recovery. DX9 appends `gui_draws` and `clouds_us`.
Check settings and actual VP, cap, weather, entities, atlas occupancy,
view and distance before comparing matching phases or route segments.
Report time-weighted FPS, p95/p99, stalls, mesh backlog, throughput,
time to installation, VB and index traffic, driver waits, RSS and
available memory. Keep raw tails and flag paired exclusions. Look for
late uploads on turns. A combined result cannot attribute a regression
to one individual change. Repeat or isolate only disputed scenes.

## Walk 25 results · GMA3150 at two chunks

Rows ran first (103047Z), Base second (103547Z). Compare the common
moving distance [0,743) excluding [171,185) and [675,693) in both with
the Walk 19 background filter. Both installed 1,880 staged sections.

| Metric | Base | Rows |
| --- | ---: | ---: |
| CPU time in HUD updates, ms | 3,004 | 733 |
| HUD updates at rest, ms/frame | 1.176 | 0.321 |
| Draw calls/frame | 236 | 257 |
| Synchronous updates | 250 | 319 |
| Moving FPS | 19.86 | 19.38 |
| Frame p95 / p99, ms | 75.86 / 91.50 | 76.31 / 93.11 |
| Frames above 100 ms | 11 | 15 |
| Mean staged latency, ms | 70.22 | 74.86 |

HUD CPU time fell in all 42 segments. The same 111 ordinary patches
arrived in both runs. HUD animation dominated despite terrain animation
being off. The initial atlas layout differed (two vs three main pages)
and GUI draw time rose in Rows. A similar variation in draw count existed
before Rows. Keep Rows as a candidate and test stationary views too.
Over the full moving samples FPS was 19.61 vs 19.14, with 24 vs 19 frames
above 100 ms. The raw worst frame fell from 201.46 to 144.40 ms, but
the excluded background intervals affect that comparison.

## Walk 25 · Patch the shared DX9 atlas by row

| Command | CPU pixel updates |
| --- | --- |
| `/profiler start client walk_base` | Walk 24 with the scalar tile loop |
| `/profiler start client walk_rows` | Clip to touched spans and skip unchanged cells |

Run Rows then Base on GMA3150 at two chunks. Start each from a fresh
client, take the same path to the start and wait about 30 s there after
joining. Both Walk 24 recordings had about 32–33 s from join to capture.
Use the same settings and view. Start recording, stand 10 s, walk with
the usual pause, stand 10 s and use `/profiler stop`. Save both logs and
profiles. Both arms use Feed and Repeat on SWVP. HWVP keeps Coalesce.
The experiment does not require a fresh atlas or a manual camera turn.

The GUI patches stage took 3.20 and 3.09 s across the interior five-second
blocks in Walk 24 (two blocks trimmed at each end). It includes updates
to the shared HUD and entity atlas, even with terrain animation off.
B clips each update to the affected cell rows, copies their intersections
and replicates clamped edges, including the partial final tile. Exact byte
equality can suppress a dirty notification on an already present cell.
First writes still change presence, even if fully transparent. Preserve
previously queued writes, dependent model windows, beam invalidation,
upload order and physical page policy. No new persistent pixel cache.

Schema 25 has 44 client and 306 DX9 fields.

- `hud_patch_us` and `hud_patch_cycles` cover both CPU update loops.
  `hud_animation_us` is the nested HUD animation loop. `hud_patch_n`
  and `hud_patch_bytes` describe frame-provided patches only. Compare
  `hud_animation_n` and `hud_animation_bytes` separately. These exclude
  hardware uploads and the later texture budget check.
- `atlas_dirty_n` counts returned IDs including dependent windows before
  deduplication or checking physical placement. `atlas_unchanged_n` counts
  native cells skipped in B. See `tile_bytes` for actual tile submissions.
- `new_main_up_n` and `new_main_up_us` count the first attempted
  DrawIndexedPrimitiveUP with each newly allocated main page in the same
  measured dynamic pass. This is a subset of `dynamic_up_us`. A buffered
  draw or use in a later pass may go unobserved. Compare initial page
  counts, compact state, uploads, long frames and total frame cycles.
  These clocks measure host elapsed time, including possible waits.

## Walk 24 results

`d06c255531`, Atom N455 / GMA3150, two chunks, SWVP, exclusive 1024×600.
Base then Feed, 744.40 and 744.50 blocks. Moving FPS before filtering
was 19.99 → 19.86 with 21 → 23 frames over 100 ms. Both installed 1,975
staged sections with zero stale results. The Walk 19 paired background
filter removes [42,73) from [0,744) in both walks.

| Paired moving intervals | Base | Feed |
| --- | ---: | ---: |
| FPS | 20.24 | 20.15 |
| p95 / p99 frame, ms | 74.60 / 91.82 | 75.48 / 89.88 |
| Worst frame, ms | 153.15 | 196.11 |
| Frames over 100 ms / total excess, ms | 12 / 119.60 | 11 / 161.04 |
| Frame thread cycles/frame, millions | 77.05 | 76.76 |
| Staged sections | 1,881 | 1,881 |
| Mean staged wait before admission, ms | 36.09 | 19.66 |
| Mean admission to CPU delivery, ms | 43.00 | 47.80 |
| Mean / max staged backlog to CPU, ms | 79.09 / 498.48 | 67.46 / 282.71 |
| Staged over 100 / 250 ms | 524 / 47 | 427 / 4 |
| Complete immediate VB samples | 1,368 | 1,328 |
| Mean / max backlog to immediate VB, ms | 67.07 / 500.58 | 61.72 / 232.09 |
| Synchronous updates / max delivery, ms | 249 / 379.01 | 258 / 810.90 |
| Peak sampled upload reservations, MiB | 1.45 | 3.50 |
| Peak CPU terrain mesh storage, MiB | 35.13 | 35.42 |

Keep Feed for further SWVP testing. Across 89 opportunities B submitted
73 extra sections in seven frames and installed all 73. Total additional
submission time was 4.18 ms with a 0.78 ms peak. Neither sends nor
completions coincided with a frame over 100 ms. The VB sample excludes
partial or hidden uploads and includes both kinds of delivery. The
longest B synchronous update spent 810.37 ms waiting for admission at
block 351.7 during repeated edits. Its frame took 34.81 ms. Feed only
acts on new geometry. Both queues drained. RSS started at 515 / 614 MiB
and peaked at 718 / 749 MiB across the entire recordings.

Load differed. At [480,500) both installed 46 staged sections, including
eight extra sends in B. This interval accounted for 39 of A's 47 staged
deliveries above 250 ms. Excluding it gives 71.78 → 67.03 ms mean staged
delivery and 8 → 4 above 250 ms. B had no extra sends in [656,704).
One pair supports a latency trial but cannot establish an FPS gain.

Both worst frames had zero synchronous updates or staged installations.
A at 225.8 blocks allocated a 4 MiB main page (7.39 ms) and spent
34.57 ms in dynamic UP draws. B allocated its page earlier at 36.2
blocks. At 241.7 blocks B recorded 57.41 ms of tile packing within
77.16 ms of dynamic submission, with only 37.31 million thread cycles
for that entire submission. An interruption is possible. Both compact
layouts were already managed on entry, with 34 / 48 occupied slots and
3 / 2 main pages. The first UP draw was not isolated in this capture.

## Walk 24 · Feed the DX9 worker during bursts of edits

| Command | Admission after the normal automatic time stop |
| --- | --- |
| `/profiler start client walk_base` | End the pass as usual |
| `/profiler start client walk_feed` | Offer new non-urgent sections to the worker |

Run Base then Feed on GMA3150 at two chunks with automatic upload budgets.
Use a fresh client per arm and wait about 60 s at the start after joining
in each run. Start recording, hold 10 s, walk the same route with the
usual pause, hold 10 s and use `/profiler stop`. Keep camera and settings
unchanged. Save both profiles and logs. Both arms include Walk 23 Repeat
on SWVP to isolate admission. HWVP keeps Coalesce without Repeat.

Only B can extend an automatic pass with synchronous work and zero
outstanding terrain reservations. The worker can still be busy with
other tasks. Preserve the urgent suffix and try the nearest new sections
first. Skip empty meshes, use the existing worker checks, byte quota,
tickets and non-blocking send, and stop on refusal. Leave unsent work in
order for the next frame. Never perform extra inline conversions. The
trial allows a quarter of the automatic budget for submission (0.5 ms
at 2 ms). This is a soft limit checked between offers. The final offer
and queue compaction can overrun it. Explicit player limits always win.

Schema 24 adds the following counters.

- `feed_idle_n` counts opportunities in both arms. In B, `feed_candidate_n`
  sums the non-urgent prefix lengths before filtering. `feed_skip_n`,
  `feed_send_n`, `feed_send_bytes`, `feed_limit_n`, `feed_full_n` and
  `feed_rejected_n` describe the extra attempts and stops. `admit_n`
  includes sends. `admit_time_n` preserves the original stop.
- Compare `feed_budget_us` with `feed_work_us` and `feed_peak_us`. Check
  frame tails, synchronous delivery, stale tickets, CPU cycles and RSS.
- For completed staged deliveries, `staged_dispatch_us` measures waiting
  before admission. Subtract it from
  `pipeline_us - sync_pipeline_us` to get elapsed time after admission.
  Both paths record maxima and counts above 100
  and 250 ms. `feed_installed_n`, `feed_pipeline_us` and its maximum
  cover the subset delivered to the CPU via the extra pass. Check
  `resident_*` separately for vertex-buffer availability.

## Walk 23 results

`0642c95a5c`, Atom N455 / GMA3150, SWVP, two chunks, exclusive 1024×600,
dry. Repeat first (744.33 blocks), Base second (745.75). Moving FPS
before filtering was 19.79 → 19.82. Use the Walk 19 paired background
filter on [0,744), excluding [344,363) and [456,483) from both runs.

| Metric | Base | Repeat |
| --- | ---: | ---: |
| FPS | 19.62 | 19.50 |
| p95 / p99 frame, ms | 76.84 / 89.72 | 80.36 / 107.81 |
| Worst frame, ms | 134.97 | 206.10 |
| Frames over 100 ms | 3 | 36 |
| Synchronous updates / repeated key | 258 / 199 | 408 / 331 |
| Raw synchronous input, MiB | 61.82 | 90.83 |
| Conversion plus input checks and saves, ms | 1,121 | 1,437 |
| Same per raw MiB, ms | 18.13 | 15.82 |
| Mean / max synchronous delivery, ms | 44.89 / 544.79 | 35.30 / 420.54 |
| Staged deliveries | 1,850 | 1,859 |
| Mean staged backlog to CPU installation, ms | 76.29 | 103.23 |
| Staged over 250 ms | 27 | 142 |
| Frame thread cycles/frame, millions | 79.38 | 78.79 |

B skipped 42 of 408 conversions, 16.00 MiB (17.6%) of raw input. Checks
and saves cost 52.22 and 82.27 ms. Peak snapshot capacity was 1.90 MiB
with 76 evictions and zero bypasses. The lower cost per MiB makes Repeat
a candidate. Different edit loads and hit concentration in two short
stretches leave the overall gain unresolved.

B started about 15 s after joining versus 64 s in A. 22 of B's 36 long
frames preceded the first input check. The 206 ms frame had zero
synchronous updates and staged deliveries. Excluding the first 64
blocks in both arms yields 19.96 → 20.22 FPS, p99 88.25 → 92.73 ms
and 3 → 9 frames above 100 ms. The slowdown at the start has no
established cause. Retain it in the primary comparison.

At [656,704), both installed 147 staged sections. Synchronous work rose
from 16 to 44 updates and automatic time stops from 10 to 33. Mean
staged delivery rose from 67 to 216 ms, with 0 → 57 above 250 ms. In
32 of B's 33 stops there was work waiting and zero reserved terrain
bytes at the sample. Walk 24 tests whether earlier submission helps.

## Walk 23 · Skip identical DX9 section conversions

| Command | Synchronous replacements |
| --- | --- |
| `/profiler start client walk_base` | Walk 22 Bounds on SWVP, Coalesce on HWVP |
| `/profiler start client walk_repeat` | Same policy plus exact input comparison |

Start with GMA3150 at two effective chunks. Use a fresh launch for each
arm, Repeat then Base. Stand still 10 s, walk the normal route with the
usual pause, stand still 10 s and use `/profiler stop`. Save both profiles
and logs. Keep the camera and graphics settings the same. No manual turn.

Walk 19 compared encoded bytes after conversion. Here B compares the
original Solid and TS vertices before any conversion. Entries belong to a
section key and its current geometry revision. Require identical side
partitioning, live block entities, bounds, pass lengths and all vertex
bytes, including color, light and UV. A hit keeps the CPU mesh, atlas
coordinates, alpha plan and any existing slices. It updates occlusion
and the block-entity revision immediately. Normal demand handles missing
slices. The cache holds no GPU resources. Clear it on world/capture
changes and remove unloaded columns. New bulk deliveries and ordinary
gameplay do not use it. No change to the time budget or edit priority.

B keeps up to four recent replacements and 2 MiB total input capacity.
These are experimental limits. In Walk 22 B, among 181 frames with a
single synchronous conversion, 129 repeated a key and matched the vertex
counts of some previous single conversion within four such frames.
Extending that window to eight only raised the count to 131. The 129
frames contained 636 ms of conversion. The largest isolated payload
was 0.643 MiB at 32 bytes per output vertex, about 0.482 MiB of input
at 24 bytes per vertex without splitting. Equal lengths alone give no
evidence of identical contents.

Schema 23 records the following per frame.

- `input_n` and `input_bytes` cover geometry-bearing synchronous
  replacements in both arms. `input_hot_n` requires matching sides,
  blocks, key and revision. `input_compare_n` also requires matching
  bounds and both lengths. `input_hit_n` and `input_hit_bytes` count exact
  hits and raw input bytes. `input_hit_resident_n` counts hits already
  on the GPU. These are not necessarily avoided upload bytes.
- Include `input_check_ns` and `input_save_ns` in the cost alongside
  `sync_us` when comparing CPU-side elapsed time per MiB. Check total
  queue time, cycles, VB traffic, frame tails, RSS and idle controls too.
  `input_saved_bytes` counts copies into snapshots. `input_live_bytes`
  and `input_peak_bytes` charge capacity. `input_evict_n` counts cold
  evictions and `input_bypass_n` covers oversized or failed saves.
- `sync` and pipeline latency include hits. Conversion-only fields
  (`sync_us`, `sync_bytes`, vertex counts) exclude hits. No fresh upload
  clock is started for a reused revision. `sync_over100_n`,
  `sync_over250_n` and `sync_over500_n` measure backlog to CPU delivery,
  independent of staged arrivals.

## Walk 22 results

`288fc5e598`, Atom N455 / GMA3150, two chunks, SWVP, side culling,
exclusive 1024×600, dry. A then B, 745.62 and 745.15 blocks. Apply the
Walk 19 paired background filter to [0,745), removing [551,576) in both.
The full moving intervals had 20.00 → 20.17 FPS with 16 → 8 frames
above 100 ms. All rows below use the paired clean intervals.

| Metric | Base | Bounds |
| --- | ---: | ---: |
| FPS | 20.16 | 20.26 |
| p95 / p99 frame, ms | 75.26 / 91.13 | 75.20 / 91.62 |
| Worst frame, ms | 125.92 | 116.45 |
| Frames over 75 / 90 / 100 ms | 148 / 34 / 11 | 148 / 39 / 8 |
| Summed excess over 100 ms, ms | 113.97 | 70.46 |
| Mean staged backlog to CPU installation, ms | 81.23 | 76.17 |
| Staged over 100 / 250 ms | 575 / 24 | 506 / 17 |
| Staged deliveries / stale tickets | 1,879 / 0 | 1,878 / 1 |
| Worker Solid output vertices | 5,047,220 | 5,043,528 |
| Solid packet build, worker ns/vertex | 269.22 | 189.51 |
| Solid packet build, synchronous ns/vertex | 202.55 | 149.41 |
| Entire worker conversion, ms | 2,538 | 2,133 |
| Entire synchronous conversion, ms | 1,064 | 966 |
| Synchronous updates / repeated key | 242 / 180 | 254 / 191 |
| Mean / max synchronous delivery, ms | 47.68 / 431.72 | 51.53 / 1,521.87 |
| Frame thread cycles/frame, millions | 77.42 | 77.10 |

Keep Bounds on SWVP. The nested Solid time per vertex improved in all
42 worker and 8 synchronous 16-block segments with at least 10,000
vertices of the respective type in both arms. They share one pair of
walks. A sustained FPS or p99 improvement is unproven. The peak sampled
RSS difference (702 → 611 MiB) started with a 69 MiB launch difference.

B waited 1,519 ms before dispatching one replacement near block 684
during 23 consecutive frames with synchronous conversions. The frame
itself lasted 69.6 ms. 105 of 130 auto-time stops in B coincided with
synchronous work. This motivates measuring exact input reuse. Both
worst frames were near block 226 with zero staged installations, a new
4 MiB atlas page and a dynamic DrawIndexedPrimitiveUP cost of 27 / 20 ms.
Investigate that event separately.

## Walk 22 · Prepare SWVP Solid bounds during the vertex copy

| Command | GMA3150 path |
| --- | --- |
| `/profiler start client walk_base` | Walk 21 Pool, independent scans |
| `/profiler start client walk_bounds` | Same policy, combined copy and bounds, packed edge boxes |

Run Base then Bounds on GMA3150 at two effective chunks, with a fresh
client each time. Keep the same view and settings, including side
culling. Hold 10 s, walk the usual route with the usual pause, hold
10 s at the finish, then `/profiler stop`. No manual turn. Save both
profiles and logs. Both commands use Coalesce on HWVP, so this pair
only tests SWVP. Ordinary play stays unchanged.

The candidate leaves face planes and edge boxes in section space. It
rounds XYZ together when building the latter. It translates each vertex
once and measures the values being copied into the output. Both levels
share the scan even when a fine interval crosses a coarse boundary. The
coarse ranges still get first claim on the same 128 slots. When neither
level fits, the bucket still receives bounds for that packet. No change
to visibility tests, TS, worker limits, submission order or edits.

Check schema 22 and `copy_bounds` false then true. Compare
`staged_solid_build_ns` and `sync_solid_build_ns` separately per Solid
vertex, using sums over matched segments. These nested wall times cover
packet preparation after atlas grouping through the last cluster,
including faces, edge boxes and translation. Staged timings are reported
at accepted installation and can include worker descheduling. Do not
add them to the encompassing conversion times or to frame time.
Check conversion, section latency, frame tails on arrival and edit
frames, total cycles, RSS and idle controls. On the earlier Intel A,
164 frames with staged installations after block 50 averaged 69.6 ms
versus 49.4 ms overall and accounted for 52 of 116 frames over 75 ms.
This association motivates testing both conversion paths.

## Walk 21 results · reverse order and Radeon

Same build, dry, exclusive 1366×768 at nine chunks. GT 310M ran B
then A, HD 4570 A then B. Both reached 7,281 staged installations
per full walk. Apply the Walk 19 paired background filter. On NVIDIA
use [0,747) except [271,290). On Radeon use [0,746) except [12,40),
[47,70), [83,101), [219,244), [370,402), [686,700) and [739,746).

| Moving metric, Pool → Coalesce | GT 310M | HD 4570 |
| --- | ---: | ---: |
| FPS, all moving frames | 110.50 → 110.27 | 81.04 → 80.67 |
| FPS, paired clean distances below | 110.07 → 109.80 | 81.24 → 80.74 |
| p95 frame, ms | 14.63 → 14.38 | 19.96 → 20.01 |
| p99 frame, ms | 18.57 → 18.10 | 23.88 → 24.00 |
| Worst frame, ms | 76.39 → 32.65 | 37.57 → 41.29 |
| Frames over 25 / 50 ms | 22 / 2 → 7 / 0 | 59 / 0 → 57 / 0 |
| Staged installations | 7,121 → 7,121 | 5,731 → 5,678 |
| Mean staged delivery, ms | 11.50 → 12.09 | 21.95 → 20.79 |
| Synchronous replacements | 2,227 → 2,110 | 1,153 → 1,194 |
| Direct VB uploads | 1,466 → 733 | 966 → 351 |
| Direct VB traffic, MiB | 494.62 → 231.55 | 350.20 → 99.14 |
| Total VB traffic, MiB | 1,323.87 → 1,086.35 | 998.01 → 745.85 |
| VB cycles, millions | 4,589 → 4,211 | 3,050 → 2,651 |
| Total VB wall time, s | 6.57 → 5.13 | 1.82 → 1.39 |
| Present wall time, s | 9.03 → 11.34 | 2.38 → 2.14 |
| Frame thread cycles/frame, millions | 21.90 → 21.76 | 25.05 → 25.16 |

NVIDIA repeated the p95/p99 improvement. The two long A frames spent
65.4 and 68.5 ms in Present. VB locks fell from 3.71 to 2.54 s, but
VB plus Present grew from 1.00 to 1.05 ms/frame. On Radeon, this sum
fell from 0.452 to 0.384 ms/frame while Solid, Entity and TS together
rose from 2.87 to 2.95 ms/frame. The longest frames in both arms
included ordinary demand near block 521. Peak RSS grew by 33 / 40 MiB
with a starting difference of 40 / 44 MiB. No terrain evictions.

Keep Coalesce as an HWVP candidate for the lower cost of VB updates.
Neither an average FPS gain nor elimination of rare stalls is established.
No urgent deferred returns across either full pair. Check sudden turns
automatically and repeat the small Radeon loss at final validation.
Use Pool on SWVP.

## Walk 21 results · first pairs

`a974aff3f6`, dry, same settings within each pair. A is Pool and B
Coalesce. GT 310M ran A then B at nine effective chunks (HWVP), GMA3150
B then A at two (SWVP). No deliberate camera turn in these recordings.
Use Walk 19 filtering for background load. On NVIDIA, exclude [154,168)
and omit the return segment −120 < relative X < −104 on both walks. B
reversed by 2.873 blocks at +132.136 s. Subtract the 5.746 extra blocks
from subsequent path length and stop both at 747. On Intel, omit [421,448)
and stop both at 744. The second Intel comparison additionally excludes
[0,50), before the first B eligibility test, to show sensitivity to the
early CPU burst. It is part of the same pair.

| Moving metric A → B | GT 310M | GMA3150 | GMA3150 after 50 |
| --- | ---: | ---: | ---: |
| FPS | 110.84 → 111.81 | 19.97 → 19.75 | 20.25 → 20.26 |
| p95 frame, ms | 14.91 → 14.20 | 74.85 → 77.17 | 73.64 → 74.08 |
| p99 frame, ms | 19.53 → 18.16 | 94.39 → 98.89 | 91.49 → 87.56 |
| Worst frame, ms | 29.53 → 55.75 | 111.26 → 168.32 | 111.26 → 129.31 |
| Frames over 50 ms (Intel over 100) | 0 → 1 | 10 → 26 | 10 → 7 |
| Staged installations | 6,947 → 6,947 | 1,888 → 1,889 | 1,751 → 1,752 |
| Mean staged delivery, ms | 12.51 → 12.11 | 82.32 → 81.53 | 82.25 → 80.48 |
| Synchronous replacements | 2,013 → 2,322 | 370 → 257 | 370 → 257 |
| Total VB uploads, MiB | 1,289.76 → 1,032.36 | 376.77 → 328.47 | 359.72 → 308.45 |
| Frame thread cycles/frame, millions | 21.49 → 21.47 | 77.92 → 78.63 | 76.82 → 77.17 |

310M deferred 877 writes on the shared route. 757 revisions (271.72 MiB)
were superseded and 120 prefetched. VB time fell 7.16 → 4.98 s, including
4.24 → 2.49 s in locks. Present increased 9.96 → 10.63 s. Frames over
20 ms fell 130 → 84, but >33 ms rose 0 → 4. None of the four had a
deferred return. The worst B frame spent 41.25 ms in the lock for a
32,160-byte ordinary arrival. Idle start / end were 110.36 → 110.35 /
91.10 → 89.99 FPS.

GMA had 19 long frames at blocks 31.9–49.2 before any synchronous
conversion in B. A streamed Ogg opened around +15 s, with the process
using 1.72–1.96 logical CPUs in seconds 15–20. This is a correlation.
The first coalescing check was at 54.58 blocks and the first deferral
at 111.35. Full-motion B avoided 29 of 51 writes (14.48 of 19.99 MiB).
One pair gives no clear SWVP benefit. Both devices prefetched all
remaining deferred versions and had zero urgent deferred returns during
the full captures. A camera turn remains untested.

### Walk 21 policy

Both arms use the Walk 20 Pool rule on HWVP. SWVP has no index pages.
Both install the current section, block entities, visibility and CPU mesh
immediately and release the old GPU slices. B tests the previous camera
only to predict whether to defer a single-page replacement that could
otherwise upload now. This requires an existing nonempty section, a
worker and a portal graph. The protected volume includes the entire
section, extended mesh bounds and one extra section in each direction.
No extra copy or queue is kept. Edits can supersede unuploaded versions.

A distant deferred revision becomes eligible for idle prefetch after
250 ms without another edit. The current view can make it eligible
sooner. Five game ticks and the one-section margin are trial values.
Visible demand bypasses both checks, including on a turn in the same
frame. Ordinary pressure limits and transient drawing still apply.

Schema 21 retires Reuse and its byte comparison probes. Compare total VB
bytes across all sources, locks, frame tails, Present, section delivery,
thread cycles and RSS. Count uploads avoided through replacement
(`vb_superseded_bytes`) and unload (`vb_unloaded_bytes`) separately.
`vb_deferred_bytes` includes versions later uploaded by demand or prefetch.
The two `vb_return_*_peak_us` counters measure revision age at successful
upload, including time out of view. Use `demand_us` and frame time to
check actual turn stalls. Demand returns also count toward
`demand_other_bytes`. Outstanding versions can remain at capture end.
`vb_defer_test_ns` measures the eligibility check after CPU installation.

## Walk 20 results

`86d5936b73`, HWVP, nine chunks, exclusive 1366×768, dry. The five walks
covered 747.06–747.80 blocks and installed 7,281 staged sections each.
Use the Walk 19 paired background filter below. Each comparison has its
own shared clean distances, hence different Pages values for HD 4570.
Run order was Pages, Pool on NVIDIA and Pool, Pages, Reuse on AMD.

| Moving metric | 310M Pages → Pool | 4570 Pages → Pool | 4570 Pages → Reuse |
| --- | ---: | ---: | ---: |
| Comparable blocks | 719 | 559 | 561 |
| FPS | 111.90 → 111.59 | 81.68 → 82.71 | 79.73 → 76.23 |
| p95 frame, ms | 14.56 → 14.29 | 19.66 → 19.40 | 20.56 → 20.95 |
| p99 frame, ms | 18.25 → 18.21 | 24.88 → 23.90 | 25.09 → 25.51 |
| Frames over 50 ms | 3 → 4 | 0 → 0 | 0 → 3 |
| Solid, ms/frame | 0.676 → 0.586 | 0.973 → 0.877 | 0.986 → 0.994 |
| Present, ms/frame | 0.569 → 0.502 | 0.250 → 0.288 | 0.232 → 0.507 |
| Thread cycles/frame, millions | 21.42 → 21.63 | 24.73 → 24.44 | 25.41 → 25.82 |
| Index capacity misses | 3,826 → 20 | 1,297 → 0 | 1,248 → 1,221 |
| Synchronous updates | 2,241 → 2,589 | 1,800 → 1,425 | 1,848 → 1,618 |
| Synchronous VB, MiB | 520.53 → 560.30 | 360.61 → 353.70 | 378.22 → 161.50 |
| Mean staged delivery, ms | 14.68 → 14.16 | 23.09 → 23.48 | 23.58 → 22.23 |
| Staged over 100 ms | 0 → 0 | 5 → 2 | 8 → 37 |

Pool reduced Solid in 38/44 and 26/29 complete 16-block intervals.
Peak allocated IB capacity grew from 8 to 14.56 MiB on 310M and 7.94
to 13.94 MiB on 4570. Peak sampled RSS across the captures grew by
22 and 20 MiB. No managed fallback due to driver failure. The first
NVIDIA capacity miss moved from block 25 to 552. The two long direct
VB locks took 77.9 and 76.2 ms at 206 and 374. Two further stalls were
in Present. One pair with unequal synchronous work cannot establish an
FPS or stall reduction. Before motion, 310M got 119 versus 111 FPS while
both arms were below 0.3 MiB of IB capacity. After motion it got 101
versus 99. Keep Pool as a working reference and check idle again.

On Radeon, Reuse matched 640/1,255 candidates. Synchronous VB cycles
fell from 897 to 511 million, but checking cost 408 million. Three long
frames and 36 of 37 delayed sections clustered at blocks 10–17. Even on
the 518 blocks common to all three AMD runs, excluding these events,
Pages, Pool and Reuse got 82.15, 83.18 and 78.56 FPS. Present took
0.244, 0.297 and 0.528 ms/frame. The causal contribution of the check
to the FPS loss remains uncertain. Retire Reuse from this experiment.

## Walk 20 · HWVP index pool capacity

Use the same dry server route and graphics settings. Compare Pages and
Pool on GT 310M, then Pool, Pages and Reuse on HD 4570. Each run starts
in a fresh client. At nine effective chunks, start capture, hold the view
for 10 s, walk the same route with the same turn, hold for 15 s and run
`/profiler stop`. Save the profile and startup log. SWVP has no index pool.

| Command after `/profiler start client` | Index policy | Reuse exact VB matches |
| --- | --- | --- |
| `walk_pages` | Control | Off |
| `walk_pool` | Allow extra pages on demand | Off |
| `walk_reuse` | Control | On |

Compare each change independently against Pages. Pool keeps the same
best-fit search, page size, batch order, resource lifetime, driver failure
handling and managed spill path. No extra pages are reserved at start.
The control allows min(8 MiB, mesh budget / 64). Pool tests twice the
fraction of the mesh budget and drops the fixed 8 MiB upper bound only
when memory allows it. The trial share is 1/32 of the smaller of the
mesh budget and `index_basis`, rounded down to 64 KiB pages. The control
is the floor. The factor of two is an experimental step, not an estimate
of an optimal allocation.

`index_basis` is the smallest of DXGI dedicated video capacity, available
physical RAM, remaining commit and address space sampled at capture start.
Missing data or zero dedicated memory leaves the control unchanged.
`index_limit` is the resulting ceiling. On our samples it can reach 14.5625
MiB on GT 310M and 15.75 MiB on HD 4570. The Radeon control is 7.9375 MiB
after rounding. Check actual `ib_live_bytes`, managed spill frequency,
`ib_pool_ns`, first draws, frame tails, CPU cycles, RSS and section latency.
More space can cost extra search time or increase driver paging. A lower
spill count alone is insufficient. Nine loaded chunks cannot establish
residency at 32 chunks.

Schema 20 adds eight fields to the end of each DX9 sample. The three
`ib_overflow_*_ns` timers are subsets of the existing create, lock and
first draw timings. `vb_check_cycles` includes the comparison and the
mismatch probe. `vb_lock_peak_us`, `vb_lock_peak_bytes` and
`vb_lock_peak_kind` describe the slowest single terrain lock of the frame.
Kinds 1–6 are direct, synchronous batch, arrival, demand, compaction and
prefetch. Zero means no measured lock above timer resolution.
`texture_live_bytes` samples the existing texture budget counter before
entity drawing. It excludes render targets and driver allocations.

### Walk 19 · paired motion with background load filtered

The second GT 310M pair ran B then A. GMA3150 ran A then B at two chunks.
The new captures used `5301dbbbb4`. All five startup logs matched via
LUID. The two cards with nominal 512 MiB reported 466.44 and 505 MiB
dedicated. GMA reported zero dedicated video, 64 MiB reserved system
and 192 MiB shared system memory.

For each pair, discard stationary ends and truncate to the shorter
whole-block distance. Exclude any health interval with system CPU minus
process CPU at least 0.45 logical cores, with a one-second margin on
each side. Round the affected distances out to whole blocks and apply their
union to both runs. This is an analysis heuristic. It may also capture
system driver work. Never filter on latency, FPS, a lock or Present alone.

| Moving metric, Pages → Reuse | 310M first | 310M reverse | GMA3150 |
| --- | ---: | ---: | ---: |
| Excluded blocks, upper end exclusive | 220–239, 393–420, 677–691 | 171–185 | 440–462, 534–end |
| FPS | 110.10 → 110.44 | 111.55 → 110.66 | 20.84 → 21.33 |
| p95 frame, ms | 14.93 → 14.43 | 14.56 → 14.59 | 77.33 → 72.23 |
| p99 frame, ms | 18.78 → 18.24 | 18.05 → 18.59 | 93.58 → 89.86 |
| Frames over 50 ms (GMA over 100 ms) | 4 → 5 | 3 → 7 | 16 → 6 |
| Staged sections | 6,696 → 6,696 | 7,118 → 7,118 | 1,303 → 1,316 |
| Mean staged delivery, ms | 14.54 → 14.27 | 13.85 → 14.88 | 87.45 → 79.83 |
| Synchronous VB uploads, MiB | 437.76 → 143.31 | 471.72 → 183.06 | 70.12 → 20.38 |
| Synchronous VB lock time, ms | 2,225 → 649 | 2,361 → 1,865 | 0.7 → 0.3 |
| Frame thread cycles/frame, millions | 21.82 → 21.78 | 21.39 → 21.58 | 74.73 → 73.34 |

GMA covered 512 comparable blocks. Reuse skipped 21.1 MiB on 61 exact
matches. The sum of VB wall time and check time fell by 62 ms over roughly
103 s. Input bytes and entity counts differed, so attributing the entire
FPS gain to the check would overstate the result. Late in B the system
used both logical CPUs while the process used about 1.05.

On GT 310M the traffic reduction held in both orders. FPS did not improve
consistently. Five of seven long frames in the reverse Reuse walk spent
56–81 ms in VB locks, two in Present. Nine staged sections exceeded 100 ms
near blocks 359 and 374. Peak RSS was 48 MiB higher but already 44 MiB
higher at the first sample. Treat Reuse as experimental. About 40–44% of
capacity misses had disjoint spare space in the filtered runs.

## Walk 19 · Reuse unchanged resident vertex buffers

Repeat B then A on GT 310M at nine effective chunks, exclusive 1366×768,
VSync off and the same nonbinding cap. Use A then B on GMA3150 at two
chunks. Keep the start, view, turn, graphics and audio settings the same.
A startup log alone suffices to check adapter memory on HD 4570.

| Arm | Command | Synchronous replacements |
| --- | --- | --- |
| A | `/profiler start client walk_pages` | Walk 18 Pages |
| B | `/profiler start client walk_reuse` | Keep complete resident slices on an exact vertex match |

1. Launch a fresh client for each walk. Start the capture and stand still for 10 s.
2. Walk the usual route for about 150 s, keeping the same pause at the turn.
3. Hold the final view for 15 s with chat closed. Run `/profiler stop`.
   Save the profile and log before restarting.

Both arms use the same retention, decoder and memory budgets. HWVP uses
live index pages in both arms. SWVP keeps its own index submission path.
Only B checks the previous uncompressed CPU shadow of a synchronous
replacement. All encoded vertex bytes, vertex count and format must match.
The complete source must still be resident in live arenas of the same
region and layout. Device loss, reset, incomplete coverage, hidden
sections, compressed shadows and changed data use the normal update path.
A hit transfers the existing slices without adding a GPU reference or
delaying an edit. Both arms install the new section revision, CPU shadow,
visibility, bounds, face data, translucent plan and block entities.

Use `vb_sync_*` for all synchronous VB calls including split and SWVP
batches. `vb_direct_*` remains the single-page HWVP subset. Both are
included in total VB and arrival counters. Compare actual uploads against
`sync_bytes` and `sync_repeat_n` to control for changing server activity.
`vb_check_*` counts resident candidates, including compressed, layout and
size exclusions. `vb_match_*` counts exact hits and their payload. A match
does not imply the baseline had budget to upload the same page.
`vb_probe_*` measures complete matching quad prefixes and suffixes on
every sixteenth raw mismatch in the same format. This only estimates the
scope for partial updates. The probe is nested inside `vb_check_ns`, which
is inside `sync_apply_us`. All work counts towards the observed frame.

### Memory diagnostics

The startup log and Walk metadata record separate memory sources in bytes.
`available_bytes` in the log and `driver_memory_at_init` in the profile
are the same D3D9 estimate for textures. It can include system memory.
A single optional DXGI 1.1 probe reports `dedicated_video_bytes`,
`dedicated_system_bytes` (reserved RAM) and `shared_system_bytes`
(potentially shared RAM). These describe capacity. They cannot establish
available VRAM, actual residency or whether a GPU has separate memory chips.

`vram_source=dxgi_luid` matches the HAL via the D3D9Ex enumeration
interface and vendor/device IDs. If Ex is unavailable, `dxgi_pci` requires
a unique match including subsystem and revision. An ambiguous or failed
probe reports `unknown`. Zero is a valid reported capacity. The probe
does not create an Ex device or change allocation limits in either arm.

Compare mesh budget, actual GPU payload, evictions,
transient draws, shadow pressure and the five-second RAM, commit and
address-space samples. When an index request spills, record the sum of
reusable space, largest contiguous span and number of recyclable pages.
Average these counters over `ib_overflow_n`. Free pages contribute their
whole capacity, pinned pages only their unwritten tails. A fragmented
spill would fit the aggregate reusable space but no individual span.
Pinned dead prefixes remain unavailable until the last handle expires.
No readback, extra allocation or budget increase is needed for the probe.
Test large radii with that many actual loaded columns. A nine-chunk server
cannot establish residency at 32 chunks.

### First GT 310M pair before background filtering

`a060927448`, nine effective chunks, A then B, 747.0 / 747.3 blocks.
All timings below cover motion only.

| Metric | Pages | Reuse |
| --- | ---: | ---: |
| FPS | 110.23 | 111.02 |
| p95 / p99 frame (ms) | 14.86 / 18.83 | 14.33 / 18.21 |
| Frames over 20 / 50 ms | 115 / 4 | 88 / 6 |
| Synchronous replacements | 1,779 | 1,998 |
| Synchronous VB uploads | 1,452 | 541 |
| Synchronous VB payload (MiB) | 464.94 | 157.15 |
| Synchronous VB lock time (ms) | 2,673 | 737 |
| Frames with over 5 ms in those locks | 273 | 63 |
| Peak GPU mesh payload (MiB) | 186.50 | 187.07 |

Reuse matched 891 of 1,432 candidates (335.68 MiB). Checks including the
mismatch probe cost 93.54 ms in total. Both runs delivered 7,281 staged
sections with none over 100 ms. Five of B's six frames over 50 ms spent
most of their time in Present. Both runs stalled on item geometry at
block 178. Sampled process RSS peaked 137 MiB higher in B, with a gap
already visible before motion. Repeat in reverse order before drawing
conclusions about FPS, stalls or RAM. About 42% of index page spills in
each walk had enough aggregate reusable space but no contiguous span.

## Walk 18 results

`66333c0c5f`, exclusive 1366×768, HWVP, nine effective chunks, VSync off.
Dry routes with valid motion frames. Each machine ran Decode then Pages
and reversed the order in pair 2. Decode is the Walk 16 reference.
Pages keeps live index ranges until their last reference expires.

| Moving metric | 4570 A1 → B1 | 4570 A2 → B2 | 310M A1 → B1 | 310M A2 → B2 |
| --- | ---: | ---: | ---: | ---: |
| FPS | 73.94 → 79.93 | 74.45 → 78.98 | 108.41 → 109.54 | 109.54 → 111.53 |
| p99, ms | 28.30 → 25.12 | 27.81 → 24.81 | 19.16 → 19.21 | 19.06 → 19.06 |
| Frames over 33 ms | 24 → 6 | 17 → 4 | 5 → 9 | 4 → 5 |
| Frames over 50 ms | 2 → 0 | 0 → 0 | 3 → 6 | 2 → 2 |
| Solid, ms/frame | 1.900 → 0.977 | 1.840 → 1.013 | 1.137 → 0.671 | 1.126 → 0.653 |
| Present, ms/frame | 0.150 → 0.244 | 0.127 → 0.185 | 0.437 → 0.585 | 0.482 → 0.566 |
| Frame thread cycles/frame, millions | 26.72 → 25.21 | 26.68 → 25.76 | 22.15 → 21.66 | 21.83 → 21.38 |
| Staged backlog to CPU install, ms | 26.77 → 20.39 | 24.30 → 22.20 | 13.31 → 14.28 | 14.82 → 14.23 |

HD 4570 gained 8.1% and 6.1% FPS. Solid passes over 16 ms fell from
40 to zero across the two walks. On GT 310M Solid got cheaper in all
44 matched 16-block intervals per pair. Direct VB locks averaged
1.27 → 2.05 and 0.92 → 1.88 ms/call. Frames with over 5 ms in those
locks rose from 172 → 373 and 144 → 371. Direct payloads grew from
456 → 549 and 503 → 591 MiB. In the second pair, 14 segments within
20% of the reference repeat count had 723 → 712 calls and still saw
0.97 → 1.55 ms/call. Lock and Present are CPU wall times. The traces
cannot identify the underlying GPU work or prove a queue stall.
The extra long-frame risk remains open on NVIDIA. Retain Pages as
the next experimental reference and isolate synchronous vertex traffic.

Walk 18 Pages appends multi-range indices with NOOVERWRITE into the smallest remaining
tail that fits. A batch keeps a weak handle while its ranges remain valid.
Only pages without any remaining handles can restart with DISCARD. The
runtime can then retire earlier GPU reads. Even a long-lived batch keeps
its indices without a forced copy into a persistent buffer. Reset and
capture stop expire the handles. Single ranges keep the shared quad buffer.
No changes to software VP, geometry, visibility, draw order or normal play.

Pages allocate lazily in 64 KiB units up to 192 KiB for a complete INDEX16
batch. The experimental pool is capped at the smaller of 8 MiB and 1/64
of the mesh budget, rounded down to whole units. This cap is separate
from the vertex budget. When no page fits, only that upload uses a managed
buffer. A failed stream upload retires the pool before device recovery
or managed fallback. The client never drops geometry to meet this limit.

Check `block_decode`, `stream_indices` and `index_limit`. Compare frame
tails, CPU cycles, Solid plus Present, section latency, uploaded bytes
and RSS. `ib_live_bytes` measures allocated page capacity. The two
`ib_*_visible_bytes` counters measure submitted payload in each storage
type. Track actual capacity misses with `ib_overflow_n` and
`ib_overflow_bytes`, driver fallback with `ib_fallback_n` and page creations
with `ib_alloc_n`. The `ib_*_ns` fields are nested CPU wall times, summed
per frame. Pool lookup excludes creation. First draw includes binding.
Release covers replacements and retired ranges inside the Solid loop.
Dead arena removal is part of planning. Waits can shift to Present.
These timings do not measure GPU execution.

## Walk 17 results

`a361e79c71`, HD 4570, same settings as above. The first pair ran A then B,
the repeat B then A. A used managed buffers. B appended to four rotating
256 KiB pages, promoting surviving ranges to managed buffers on reuse.
All four walks were dry and had no invalid motion frames.

| Metric | A1 | B1 | A2 | B2 |
| --- | ---: | ---: | ---: | ---: |
| Full walk FPS | 74.23 | 72.71 | 74.16 | 77.11 |
| Full walk frames over 33 ms | 23 | 40 | 29 | 12 |
| Full walk index uploads, MiB | 238.74 | 381.09 | 246.32 | 387.89 |
| Promotions to managed buffers | 0 | 15,257 | 0 | 15,261 |
| Promoted payload, MiB | 0 | 138.81 | 0 | 142.41 |
| Common route FPS | 73.10 | 71.93 | 71.93 | 75.74 |
| Common route p99, ms | 28.37 | 28.88 | 29.41 | 26.41 |
| Common route frames over 33 ms | 22 | 33 | 28 | 11 |
| Common route Solid cycles/frame, millions | 3.047 | 2.719 | 3.144 | 2.638 |
| Common route staged sections | 7,124 | 7,124 | 6,981 | 7,124 |
| Common route synchronous updates | 1,689 | 1,612 | 2,112 | 1,577 |

A2 turned 7.68 blocks farther along the X axis than B2 and skipped the
pause. Compare outbound and return separately using camera position.
The common route excludes the entire turn from all four walks at 352
blocks of relative X displacement. On 16-block intervals, B reduced
Solid cycles/frame in 42/44 and 44/44 intervals. Total FPS and tail
direction changed between pairs. Synchronous work also differed.

61/65 and 29/30 full-walk B passes with Solid over 16 ms coincided with
promotions. This correlation motivates removing the forced transfers.
Keep A as the reference until whole-frame results also support a change.

## Walk 16 results

`3446211599`, HD 4570 hardware VP, nine effective chunks, same display
settings as above. Dry walks, no invalid motion frames. First pair ran
Keep then Decode. The repeat ran Decode then Keep. Values below use just
the moving part of each trace.

| Moving metric | Keep 1 | Decode 1 | Keep 2 | Decode 2 |
| --- | ---: | ---: | ---: | ---: |
| FPS | 75.46 | 72.88 | 75.64 | 77.01 |
| p95 / p99, ms | 22.60 / 27.47 | 23.20 / 28.80 | 22.32 / 27.75 | 22.51 / 27.68 |
| Frames over 33 ms | 10 | 32 | 18 | 18 |
| Worst frame, ms | 58.45 | 45.35 | 56.29 | 48.60 |
| Frame thread cycles/frame, millions | 26.35 | 26.47 | 26.26 | 25.79 |
| Staged sections | 7,281 | 7,124 | 7,137 | 7,281 |
| Mean staged backlog to CPU install, ms | 24.25 | 22.36 | 24.38 | 22.29 |
| Staged sections over 100 ms | 39 | 19 | 19 | 9 |
| Worker decode, ms/MiB excluding mixed raw copies | 7.63 | 5.04 | 8.06 | 5.34 |
| Demand preparation near 521, ms | 21.96 | 14.18 | 23.29 | 14.17 |
| Solid passes over 16 ms | 17 | 74 | 25 | 39 |

The decoder restores four XOR byte planes together with SSE2 for the
20-, 28- and 32-byte layouts. LZ4 data, predictor, partial groups and raw
copies keep their original format. Near 521 the four bursts restored
3,217,040–3,218,080 bytes of compressed geometry. Demand preparation
includes CPU work before vertex upload. Worker costs overlap frame work.
The repeat confirms faster restoration. FPS changed direction, staged
counts differed and the second route differed by up to about 1.25 blocks
at equal distance. No general FPS win is established.

All 155 Solid passes over 16 ms had an index upload on a plan miss.
125 had no vertex buffer upload. This association motivates Walk 17.
The first Decode run also had much longer Present waits on blocks
280–460. Keep the comparison within the same build and device.

## Storage policy

All arms use an 8 MiB staging budget and 64 job slots. Each job owns its
slot through consumption or discard. The initial charge estimates 192 bytes
per input vertex, 64 per block entity and 1,024 per section. HWVP holds this
charge throughout. SWVP can release unused credit after conversion and input
recycling. Untracked allocations, failed conversions and estimates above the
initial charge keep the full reservation.

CPU shadows share a separate 48 MiB budget for retained vertex capacity
and metadata. Above 44 MiB the worker can compress old revisions between
bursts. Staging, deferred edits and compaction take priority. Full storage
falls back to lossless compression.

The GPU experiment checks already resident sections every 32 frames, using
the existing portal graph. Unknown visibility leaves residency unchanged.
Both arms track the first confirmed hidden check per revision. A hidden
interval may last until the section leaves the cache. If eligible payloads
exceed the allowance, the renderer orders them by time since last visibility
and drops the oldest first. Scratch entries contain keys, timestamps and
byte counts only. Each arm can hold at most the smaller of 40 MiB and
one eighth of the GPU mesh budget at a valid check. At 75% GPU mesh usage
or higher the allowance is zero. Shared pages may consume
more than the payload, so monitor actual `gpu_bytes` too. LRU eviction,
edits, unloads and device reset always take precedence. There are no new
speculative uploads or changes to drawing, culling or player settings.

Stopping restores normal handling for subsequent submissions and visibility
checks. Existing work and buffers follow their normal lifetime.

## Walk 15 results

`e68ebd761e`, hardware VP, exclusive 1366×768, nine effective chunks,
VSync off, dry walks. No invalid motion frames. Each installed 7,281
staged sections during motion. Reference is on the left within each GPU.
The 310M discard capture ran first. The 4570 base capture ran first.

| Moving metric | 4570 base | 4570 keep | 310M keep | 310M discard |
| --- | ---: | ---: | ---: | ---: |
| Distance, blocks | 747.4 | 747.4 | 747.5 | 747.1 |
| FPS | 75.18 | 74.70 | 107.18 | 108.37 |
| p95 / p99 / p99.9, ms | 23.04 / 28.64 / 36.29 | 22.68 / 27.59 / 35.31 | 15.38 / 19.78 / 25.68 | 15.00 / 18.92 / 29.15 |
| Frames over 20 / 33 / 50 ms | 1,225 / 30 / 1 | 1,099 / 27 / 1 | 151 / 6 / 3 | 103 / 13 / 6 |
| Worst frame, ms | 78.40 | 58.78 | 79.22 | 82.79 |
| Frame thread cycles/frame, millions | 26.37 | 26.88 | 22.40 | 22.22 |
| Mean staged backlog to CPU install, ms | 23.32 | 23.18 | 15.48 | 13.73 |
| Reuploads after pruning, MiB | 61.47 | 14.06 | 13.74 | 14.32 |
| Mean / peak GPU mesh payload, MiB | 135.55 / 175.81 | 149.14 / 182.77 | 151.18 / 189.98 | 149.39 / 185.93 |
| Peak sampled process RSS over capture, MiB | 934.6 | 989.9 | 1,109.7 | 1,152.3 |

HD 4570 had identical orientation and under 0.5 block maximum step.
At equal distance the median relative position difference was about 0.07
block. Keep won 21 of 46 complete 16-block intervals. Giving each interval
equal weight, mean frame time grew by 0.005 ms. The raw FPS gap was
−0.64%. On the 280–460 segment, dynamic vertices/frame rose from 3,008 to
4,629. Preparation rose by 0.344 ms and the entity pass by 0.234 ms.
Solid and Present fell by 0.105 and 0.276 ms. Audio activity and initial
main atlas page counts also differed. The profiles cannot isolate the
cause of the small aggregate CPU increase.

At 521 the largest demand burst fell from 53.15 to 29.67 ms and from
6.02 to 3.83 MiB, including 4.86 / 0 MiB of expired revisions. Wall time
in the native VB upload was 10.51 / 4.91 ms. The worst frame fell by about
20 ms for the second pair in a row. Keep is the next latency reference
with the same 40 MiB ceiling. Its average GPU mesh payload cost an extra
13.6 MiB. There is no established average FPS gain.

On GT 310M direct page count changed from 1,658 to 1,402. Mean cost fell
from 1.815 to 0.608 ms/call and frames with over 8 ms of direct locks
fell from 61 to zero. Thread cycles/call rose from 573k to 660k. Mean VB
time fell by 0.138 ms/frame while Present grew by 0.114 ms. Frame thread
cycles per second were within 0.5% in both Walk 14 and Walk 15. Both
pairs saw fewer frames over 20 ms but more over 50 ms. All six long
discard frames in Walk 15 spent 49–74 ms in Present. The profiles do
not establish causality. Retire the direct DISCARD variant. In keep at
177.5 blocks, the resident item buffer call took 48.7 of 65.0 ms.
This identifies an independent source of stalls.

## Walk 14 results

`81ee82c6fe`, hardware VP, nine chunks, exclusive 1366×768, VSync off.
All four captures started without a compact atlas. Each installed 7,281
staged sections in total. Compare within GPU only. The Radeon reference
was recorded second. Frame statistics below cover motion only.

| Metric | 310M keep | 310M discard | 4570 base | 4570 keep |
| --- | ---: | ---: | ---: | ---: |
| Distance, blocks | 747.5 | 747.6 | 747.4 | 777.4 |
| FPS | 109.18 | 108.84 | 74.82 | 71.43 |
| p95 / p99 / p99.9, ms | 14.93 / 18.87 / 28.01 | 14.85 / 18.46 / 23.96 | 22.77 / 28.22 / 37.08 | 23.80 / 30.12 / 40.59 |
| Frames over 20 / 33 / 50 ms | 108 / 7 / 2 | 90 / 7 / 5 | 1,131 / 29 / 1 | 1,338 / 63 / 1 |
| Worst frame, ms | 65.45 | 96.29 | 78.95 | 58.32 |
| Staged sections installed in motion | 7,281 | 7,281 | 7,281 | 7,138 |
| Mean staged backlog to CPU install in motion, ms | 14.31 | 14.05 | 26.23 | 24.99 |
| Reuploads after pruning, MiB | 14.32 | 14.28 | 61.03 | 15.33 |
| Mean / peak GPU mesh payload, MiB | 150.29 / 183.52 | 150.90 / 193.07 | 135.87 / 173.30 | 150.65 / 186.19 |
| Peak sampled RSS over capture, MiB | 1,190.5 | 1,190.8 | 1,025.5 | 1,044.6 |

GT 310M had 1,292 / 1,669 direct uploads (438 / 540 MiB). All 1,669
dynamic writes succeeded with no fallback. Peak live dynamic payload was
5.26 MiB. Mean direct upload fell from 1.541 to 0.575 ms per call, with
lock time falling from 1.079 to 0.099 ms. Thread cycles per call rose
from 552k to 649k. Frames with over 8 ms total direct lock time fell
from 28 to zero. Among frames with direct uploads, p99 fell from 25.88
to 21.22 ms. Across all moving frames, VB time fell by 0.053 ms/frame
and Present rose by 0.060 ms/frame. None of the five discard frames over
50 ms included a direct upload. The worst contained 85.3 ms of dynamic
entity conversion, which includes preparing resident item buffers.
The keep capture had only 1.03 s of valid stationary tail.

On HD 4570 the largest demand burst fell from 53.77 to 28.13 ms near
distance 521 / 551. The keep run had a 14.99-block step in 35.5 ms and
its final 143 staged installs occurred 6.7–7.1 s after stopping. The track
only contains cumulative distance. Even allowing for a 30-block offset,
the approximate 280–460 / 310–490 interval dropped from 103.76 to 91.64
FPS. Mean Present grew from 0.37 to 0.95 ms there. A repeat with matching
views and positions is needed before choosing the retention policy.

## Walk 13 results

GT 310M, hardware VP, nine chunks, exclusive 1366×768, VSync off,
`f070fa18f0`. Both dry walks installed 7,281 staged sections and drained
the queue. All moving intervals were valid. A used the eight-second
deadline. B used pressure alone with the same 40 MiB allowance.

| Moving metric | A | B |
| --- | ---: | ---: |
| Distance, blocks | 746.6 | 748.1 |
| FPS | 108.71 | 109.03 |
| p95 / p99 / p99.9, ms | 15.01 / 18.34 / 25.76 | 14.87 / 18.35 / 24.19 |
| Frames over 20 / 50 / 100 ms | 92 / 3 / 0 | 76 / 4 / 0 |
| Worst frame, ms | 78.51 | 80.83 |
| Mean staged backlog to CPU install, ms | 12.73 | 12.12 |
| Reuploads after pruning, demand / prefetch, MiB | 21.10 / 40.81 | 8.83 / 6.10 |
| Demand work across the walk, ms | 293.30 | 202.55 |
| Visibility scans including releases, ms | 81.49 | 92.86 |
| Mean / peak GPU mesh bytes, MiB | 136.78 / 180.02 | 150.22 / 184.55 |
| Peak sampled process RSS over the capture, MiB | 1,199.5 | 1,190.2 |

The largest demand burst occurred at 520.16 / 521.66 blocks. Frame time
fell from 77.54 to 45.43 ms, of which demand accounted for 59.89 and
26.65 ms. In A, 7.10 of 7.34 MiB reuploaded after pruning had expired.
B still reuploaded 3.46 MiB after pruning. No device reset or arena
eviction contributed. B needed to order hidden intervals on 15 of 502
scans and recovered graph reachability for 51.65 MiB held at least 8 s.

The reduction in repeated transfers is clear in this pair. B had a lower
mean frame time in 22 of 46 full 16-block intervals. The four B frames
over 50 ms were dominated by Present (three) and Solid (one). Mean time
in vertex uploads fell from 0.408 to 0.350 ms/frame while Present grew
from 0.338 to 0.404 ms/frame. Neither a general FPS gain nor a causal
shift in driver waits follows from one pair. Stationary tail FPS was
106.59 / 96.75 with 216 / 227 entities and 5.20 / 5.89 ms preparation.
Recheck this with a fixed view and matched workload.

In 41 of 44 (A) and 27 of 31 (B) frames with cumulative terrain VB lock
time over 8 ms, the only terrain upload source was arrivals, synchronous
updates were present and staged installations were zero. Walk 14 records
the direct path explicitly to check this inference.

## Walk 12 results

Two dry GT 310M HWVP walks on `f6ada2e167`, nine chunks, exclusive
1366×768, VSync off. Both covered 747 blocks with zero invalid moving
frames and drained the queue. A released hidden sections immediately at
a known census. B used an eight-second grace. One pair can isolate a
repeated upload but cannot establish a small FPS gain.

| Moving metric | A | B |
| --- | ---: | ---: |
| FPS | 107.57 | 108.28 |
| p95 / p99 / p99.9, ms | 15.38 / 19.60 / 28.07 | 15.30 / 19.28 / 28.75 |
| Frames over 50 / 100 ms | 10 / 2 | 5 / 0 |
| Mean staged backlog to CPU install, ms | 14.19 | 12.78 |
| Staged installations / stale results | 7,281 / 0 | 7,280 / 1 |
| Reuploads after pruning, demand / prefetch, MiB | 43.46 / 72.86 | 21.13 / 42.71 |
| Demand work across the walk, ms | 431.30 | 304.86 |
| Visibility scans including releases, ms | 73.42 | 84.53 |
| Peak GPU mesh storage, MiB | 177.18 | 179.38 |
| Peak sampled process RSS over the capture, MiB | 1,125.34 | 1,124.29 |

At block 521, frame time fell from 105.71 to 81.80 ms and demand work
from 87.11 to 62.39 ms. Previously pruned revisions accounted for 11.88 of
12.82 MiB in A and 7.42 of 8.76 MiB in B. Neither device resets nor LRU
eviction explained those uploads. B held 6.61 MiB at the preceding census.
Over the walk it released 168.89 MiB on timeout and 15.39 MiB for lack of
room. Walk 13 tests whether later returns justify keeping old intervals.

The worst A frame at block 410 spent 135.03 of 152.84 ms in a VB lock
during prefetch. Across the walks, 48 and 53 frames spent over 8 ms in
VB locks. Driver stalls and the two large Present waits per arm need
separate investigation. A reduction in worst-case time alone cannot
establish that a residency change caused these stalls to disappear.

## Walk 11 results

Six dry HWVP walks on `c899271342` covered 747–748 blocks each at
1366×768, exclusive fullscreen, VSync off. The left value keeps the full
queue reservation and the right releases unused credit early. Each pair
installed the same number of staged sections (7,281 at nine chunks and
1,975 at two). Latency covers backlog entry to CPU installation.

| GPU / chunks | Moving FPS | p95, ms | p99, ms | Worst, ms | Mean staged latency, ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| GT 310M / 9 | 108.81 → 109.02 | 15.31 → 14.94 | 19.34 → 18.90 | 96.14 → 100.97 | 13.36 → 13.72 |
| GT 310M / 2 | 201.07 → 203.67 | 7.37 → 7.09 | 9.90 → 9.31 | 85.24 → 86.37 | 20.57 → 19.61 |
| HD 4570 / 9 | 75.76 → 75.09 | 22.87 → 22.79 | 28.29 → 28.77 | 111.07 → 117.11 | 22.64 → 23.06 |

Byte stops fell in all three pairs. No walk exhausted the 64 slots.
The GT 310M two-chunk candidate had 32 staged installations beyond 100 ms
versus zero in the control. One pair per configuration gives no consistent
HWVP latency benefit. Both nine-chunk pairs filled the 48 MiB CPU retention
budget with up to 213 MiB of live geometry at native stride. At two chunks
retained capacity peaked at 31.53 MiB.

GT 310M nine-chunk FPS fell from 121 to 105 and 112 to 105 between the
last two stationary seconds and the first eight blocks. Armor stand
preparation grew by 0.66 and 0.49 ms per frame. The first staged sections
installed around block 13.5. View and entity counts changed during motion.

All four nine-chunk maxima fell between blocks 520.7 and 521.6. Demand
work consumed 79–95 ms including 15–32 ms of VB uploads for 10–13 MiB.
There were no arrival uploads in those frames. Visibility pruning preceded
the bursts by several seconds. Walk 11 could not distinguish reuploads
from first uploads. The eight-second probe covers those intervals and the
40 MiB payload allowance includes margin over the observed 34–36 MiB
net drop in GPU buffers across pruning frames. These are trial settings.

## Walk 10 results

Three runs on `9f740e2143` used an Atom N455 and GMA3150, SWVP, 1024×600,
two chunks and dry weather. Each installed 1,975 staged sections and drained
the queue. J corresponds to `walk_base`, K to `walk_reuse`. L raised J's
aggregate staging budget to 16 MiB, keeping the 8 MiB single-job limit.

| Metric | J | K | L |
| --- | ---: | ---: | ---: |
| Distance, blocks | 744.97 | 744.69 | 745.29 |
| Moving FPS | 20.63 | 20.80 | 20.28 |
| Frame p95 / p99, ms | 74.00 / 86.34 | 73.12 / 86.55 | 74.95 / 91.55 |
| Frames above 100 ms / consecutive episodes | 5 / 5 | 10 / 6 | 8 / 8 |
| Worst frame, ms | 112.57 | 153.79 | 114.62 |
| Mean staged wait for admission, ms | 51.84 | 26.22 | 27.63 |
| Mean staged backlog to CPU installation, ms | 89.66 | 73.23 | 86.24 |
| Staged installations over 250 / 500 ms | 72 / 0 | 12 / 0 | 37 / 7 |
| Byte stops / frames with no admissions at those stops | 97 / 24 | 56 / 1 | 3 / 0 |
| Peak jobs / slot stops | 23 / 0 | 28 / 0 | 29 / 0 |
| Peak retained storage, MiB | 32.49 | 33.47 | 33.77 |
| Peak sampled RSS, MiB | 701 | 600 | 695 |
| Synchronous conversions | 309 | 275 | 402 |
| Stationary tail FPS | 18.47 | 18.46 | 18.42 |

K had 18.3% lower mean staged delay than J in these captures. K was
faster in 18 of the 23 complete 32-block segments. These segments share
the same two walks. No walk needed pressure compression or fallback.
L had the fewest byte stops, yet seven sections took over 500 ms to
install near block 250. The prior 13 frames exhausted the automatic
time budget while processing synchronous updates.
Walk 11 keeps the 8 MiB limit.

The Walk 9 spike at blocks 148–160 did not recur. Five of K's ten long
frames formed one episode near blocks 226–230. No admissions used extra
room there. Audio activity and synchronous workloads varied across runs.
J and K started with managed atlases. L created a streamed atlas during
the walk. One run each cannot establish a gain in FPS or memory savings.

## Earlier measurements

Letter labels below identify archived captures. The
[previous revision](https://github.com/Mamsikas/horizon-legacy/blob/9f740e2143b39b6600d452fe40276abcaec99859/docs/legacy-d3d9-chunks.md)
contains the original protocols.

The initial experiment compared CPU storage of converted terrain against
`fa9104b379` (main after #12). In one previous Atom N455 walk at two chunks,
756 of 2,974 frames included a section conversion result, a synchronous update
or terrain VB traffic. This included 26 of the slowest 30 frames. Native VB
creation, lock, copy and unlock averaged 0.26 ms over the whole walk. Of
377 MiB submitted, 167 MiB arrived on frames with no new section result or
synchronous update. These correlations motivate separating reuploads and
CPU work. They cannot establish a cause for individual stalls.

### Walk 1 results

The first pair on an Atom N455 / GMA3150, SWVP, 1024×600, two chunks,
was captured on `c83a01527e`. The moving intervals cover 744.0 and 744.5
blocks respectively. Both exclude the leading and trailing stationary
frames, and include every frame between the first and last movement.

| Metric | A, main | B, retained vertices |
| --- | ---: | ---: |
| Moving frames | 3,072 | 3,046 |
| FPS | 20.70 | 20.96 |
| Mean frame, ms | 48.32 | 47.70 |
| Median / p95 / p99, ms | 45.10 / 76.91 / 89.59 | 44.33 / 73.77 / 100.02 |
| Frames above 100 ms | 15 | 31 |
| Applied staged sections | 1,884 | 1,974 |
| Mean worker queue / conversion per staged section, ms | 39.03 / 3.31 | 21.44 / 1.57 |
| Mean staging submission to CPU installation, ms | 94.17 | 65.94 |
| Worker time publishing results, s | 8.67 | 4.93 |
| Mean accounted CPU mesh payload, MiB | 6.21 | 22.48 |
| Maximum 5 s RSS sample, MiB | 653.62 | 746.39 |

Of 23 complete 32-block segments, 21 had staged arrivals in both runs.
Mean installation latency decreased in all 21. These share the same two walks.
Both backlogs were empty by the finish. Upstream meshing consumed 7.83 and
7.72 CPU seconds. Walk 1 did not time a chunk from the server to the screen.

B retained 226.26 of 238.91 MiB on admission. 142 out of 2,233 nonempty
updates fell back to A. The first fallback occurred at 213 blocks. The
worker recompressed 105.86 MiB during movement and spent 2.05 s doing so.
The pooled storage hit its cap even at this radius. The last column shows
the percentage of new bytes admitted to shared storage during each segment.

| Distance in blocks | Mean installation ms, A → B | Frame p95 ms, A → B | B coverage |
| --- | ---: | ---: | ---: |
| 0–186 | 113.57 → 69.36 | 77.57 → 90.84 | 100.0% |
| 186–372 | 89.50 → 62.43 | 75.95 → 68.20 | 97.9% |
| 372–558 | 84.13 → 61.94 | 68.00 → 66.90 | 90.8% |
| 558–finish | 91.77 → 69.37 | 82.36 → 74.35 | 86.3% |

B had 25 frames above 100 ms in the first 64 blocks, before the first
pressure job at 81 blocks. The log shows a background Vorbis stream
starting at about 15 s. The profile shows rising CPU contention and RSS.
A had rain, B had rain and thunder. Beyond 64 blocks p99 was 89.47 vs
81.29 ms. This is a post hoc check. The cause of the initial stalls and
the full RSS difference remain open. Treat B as a provisional control.

### Walk 2 results

B waited up to 2 ms to batch results. C published each result immediately
through a channel sized for 64 outstanding jobs. Both applied the same
8 MiB staging limit, ticket checks and per-frame arrival batching.

The second pair used `2e33fcbd8a`, the same GMA3150 settings and dry weather.
C ran first. Both had about 10 s stationary at each end. Only moving intervals
are shown, except for RSS which is sampled over the whole recording.

| Metric | B, batched | C, streamed |
| --- | ---: | ---: |
| Distance, blocks | 744.72 | 744.34 |
| FPS / mean frame, ms | 20.35 / 49.14 | 20.44 / 48.93 |
| Median / p95 / p99, ms | 47.40 / 73.01 / 86.30 | 47.44 / 73.67 / 85.64 |
| Frames above 100 ms / worst frame, ms | 6 / 162.91 | 5 / 239.68 |
| Worker time publishing results, s | 4.57 | 0.01 |
| Mean staging submission to CPU installation, ms | 62.82 | 39.27 |
| Mean backlog entry to CPU installation, ms (samples) | 114.33 (2,192) | 83.43 (2,232) |
| Mean backlog entry to immediate VB upload, ms (samples) | 84.97 (1,235) | 74.53 (1,358) |
| Retained bytes as a share of arrivals | 93.71% | 96.39% |
| Fallback revisions / MiB | 118 / 14.92 | 81 / 8.56 |
| Recompressed MiB / worker elapsed seconds | 115.67 / 2.25 | 119.65 / 2.33 |
| Maximum 5 s RSS sample, MiB | 810.94 | 812.73 |

Backlog to CPU installation improved in 20 of 23 complete 32-block segments,
immediate VB arrival in 16 and mean frame time in 11. These are segments of
one pair. Both queues drained. The immediate VB subset differs, so subtracting
the averages cannot estimate time in the driver. The worst C frame included
125 ms of dynamic entity submission and zero measured chunk upload time.
C becomes the provisional control for section latency. Frame pacing remains open.

### Walk 3 results

C and D retained up to 24 MiB and started compressing above 20 MiB.
D raised the number of old revisions eligible per quiet frame from one
to four, with extras subject to a 256 KiB budget and worker availability.
E retained up to 48 MiB and compressed one revision above 44 MiB.

One walk per arm on `439afbc2a6`, GMA3150 at two chunks. D ran first,
then C and E in the same process. Each covered 743.7–744.0 blocks in dry
weather. All moving frames were present and the queues were empty at the
finish. Means and percentiles below cover the moving interval only.

| Metric | C, 24 MiB | D, batch | E, 48 MiB |
| --- | ---: | ---: | ---: |
| FPS / mean frame, ms | 20.63 / 48.48 | 20.18 / 49.57 | 20.84 / 47.99 |
| p95 / p99, ms | 74.52 / 92.09 | 79.41 / 117.99 | 72.09 / 84.72 |
| Frames over 100 ms / worst frame, ms | 19 / 160.24 | 51 / 425.22 | 2 / 110.39 |
| Staged installations / synchronous conversions | 1,975 / 271 | 1,975 / 256 | 1,975 / 429 |
| Mean staging submission to CPU installation, ms | 46.00 | 43.37 | 41.18 |
| Mean backlog entry to CPU installation, ms | 85.63 | 88.59 | 80.45 |
| Mean backlog entry to immediate VB upload, ms | 76.33 | 75.95 | 70.29 |
| Immediate VB samples | 1,407 | 1,413 | 1,488 |
| Converted MiB / share retained by bytes | 243.18 / 95.81% | 243.87 / 99.78% | 283.87 / 100% |
| Fallback revisions / MiB | 105 / 10.19 | 6 / 0.53 | 0 / 0 |
| Peak sampled raw pool / mean CPU mesh payload, MiB | 24.00 / 22.56 | 23.97 / 21.96 | 33.03 / 26.02 |
| Pressure input / output, MiB | 118.51 / 21.07 | 131.44 / 23.42 | 0 / 0 |
| Pressure worker elapsed, s | 2.34 | 2.63 | 0 |
| Installed pressure outputs read again / installed | 98 / 1,362 | 176 / 1,549 | 0 / 0 |

E is the next GMA control. It eliminated pressure compression at a mean
increase of 3.45 MiB in CPU mesh payload over C. The lowest 5 s available
physical memory sample across the three recordings was 657 MiB. Process
RSS started at different levels. The test cannot size a pool for HWVP or
a larger radius. D reclaimed space earlier and increased repeat reads.
Keep its measurements for comparison and leave it out of E and F.

Pressure work began only after 80 blocks in C and D. Of C's 19 frames
above 100 ms, 18 occurred before this point. After 80 blocks, C and E
averaged 46.60 and 46.75 ms with p99 of 80.23 and 80.47 ms. Mean backlog
to CPU latency was 79.16 and 78.87 ms. E also processed more synchronous
changes. The full-walk differences cannot establish a causal FPS gain.
E's maximum individual backlog to CPU delay was 903 ms on a frame with
one synchronous conversion and no staged completions.

D had 20 frames with over 20 ms in dynamic entity submission, totalling
1.69 s in that span. Neither later run had any. D's worst frame spent
349 ms in block entity preparation, a separate issue. The captures did
not time individual texture pages. A first-use cost is a hypothesis.

### Walk 4 results

F initialized new main pages directly in the managed texture, removing
the temporary RGBA buffer and a complete channel conversion. Both arms
used streamed delivery and the same 48 / 44 MiB retention policy.

Two fresh client launches on `4039fdc304`, Atom N455 / GMA3150, SWVP,
1024×600, two chunks, clear weather. The moving windows contain every
frame from first to last movement and cover 744.12 and 744.24 blocks.

| Metric | E | F |
| --- | ---: | ---: |
| FPS / mean frame, ms | 20.24 / 49.40 | 20.26 / 49.35 |
| Median / p95 / p99, ms | 46.39 / 74.75 / 99.82 | 46.24 / 75.16 / 93.98 |
| Frames over 100 ms / worst frame, ms | 30 / 412.19 | 20 / 404.08 |
| Mean worker submission to CPU installation, ms | 42.65 | 44.43 |
| Mean backlog to CPU installation, all / staged only, ms | 88.29 / 95.53 | 89.74 / 95.99 |
| Mean backlog to immediate VB upload, ms (samples) | 73.55 (1,401) | 77.74 (1,400) |
| Staged installations / synchronous replacements | 1,975 / 299 | 1,975 / 269 |
| Peak raw pool / peak sampled RSS, MiB | 32.49 / 721.89 | 33.01 / 724.92 |
| New main pages / initialization, ms | 1 / 19.590 | 1 / 4.191 |
| Dynamic submissions over 20 ms / total time in those frames, ms | 13 / 1,036 | 16 / 1,248 |

Both runs drained the upload queues without pressure or fallback. The
synchronous conversions replaced known sections. Work volumes differed.
Each run added one 4 MiB page near block 225.5. The full frame there took
285.79 and 236.35 ms. Only 15.40 ms of the difference was in page creation.
In E and F respectively, 23 and 14 frames over 100 ms occurred before that
allocation. Retain F as the next control. This pair cannot establish a
general gain in FPS, p99 or section loading speed.

Of 32 moving frames with at least seven tile writes, 29 spent over 20 ms in
dynamic submission. None of the other 5,907 frames did. Those 29 frames
spent only 88 ms of 2,284 ms in explicit atlas preparation. All 14 Present
spans over 20 ms coincided with these frames. A driver transfer on first
use after many managed texture updates is a hypothesis. Walk 4 counted
all layouts together and did not time native draws separately.

Summing only the part of each moving frame above 100 ms gives 1,518 ms
in E and 1,462 ms in F. The 29 frames with slow dynamic submission
accounted for 1,047 and 1,148 ms of these totals. These figures measure
excess wall time in whole frames, including overlapping causes.

The two longest frames were near block 161. Block entity preparation
took 347.64 and 332.11 ms. Neither frame allocated a page. Walk 5 measures
cold Unihex font initialization on the DX9 frame thread without warming
the font or changing glyph selection.

### Walk 5 results

G sorted writes by physical page, row and column and combined adjacent
cells into one patch. Scratch space was bounded to 512 KiB. Allocation
failure fell back to individual writes.

The two cold Atom N455 / GMA3150 walks on `3858242a56` used two chunks,
SWVP, identical graphics settings and clear weather. Moving windows
cover 742.96 and 744.89 blocks. The attached client log covers G.
Both profiles include frame timings, graphics and startup state of the atlas.

| Moving metric | F, separate patches | G, adjacent patches |
| --- | ---: | ---: |
| FPS / mean frame, ms | 20.38 / 49.06 | 20.57 / 48.61 |
| Median / p95 / p99, ms | 45.52 / 75.30 / 97.78 | 46.81 / 74.59 / 90.49 |
| Frames over 100 / 150 ms | 28 / 16 | 11 / 4 |
| Total wall time above 100 ms per frame, ms | 2,051 | 699 |
| Worst frame / Unihex within that frame, ms | 424.36 / 351.41 | 385.53 / 312.50 |
| All updated tiles / rectangles | 361 / 361 | 375 / 179 |
| Dynamic submission / strip packing, ms | 6,265 / 0 | 4,928 / 20 |
| Staged installs / synchronous replacements | 1,974 / 364 | 1,975 / 266 |
| Worker submission to installation, ms | 43.91 | 40.59 |
| Backlog to installation, all / staged only, ms | 89.20 / 99.72 | 95.60 / 101.23 |
| Backlog to immediate VB, ms (samples) | 81.12 (1,459) | 75.92 (1,378) |
| Peak raw pool / peak sampled RSS, MiB | 33.72 / 728.97 | 32.49 / 668.35 |

Keep G. For frames updating at least seven tiles on an already allocated
compact page, 21 of 21 exceeded 100 ms in F versus 1 of 14 in G. Median
CPU time in DrawIndexedPrimitiveUP fell from 70.67 to 4.11 ms and median
whole frame from 158.73 to 81.58 ms in that subset. These calls can wait
on the driver. The profiles do not expose internal driver transfers.
At 225.5 blocks G still issued 12 compact patches and allocated a main
page. At 26.4 blocks G needed only one compact patch but the first use
of the 16 MiB page still took 176 ms in UP calls.

Both runs had one lazy Unihex load near block 161. It accounted for
351.41 of 355.00 and 312.50 of 315.29 ms in block entity preparation.
The runs differ in update counts and timings. Neither a general FPS
change nor a gain in section loading speed is established. Both upload
queues drained without storage pressure. Some sections in G took more
than a second from backlog to installation even away from texture spikes.

### Walk 6 results

This revision prepared the default font's first active Unihex fallback
on the menu resource worker after DX9 selection, before capture. Font
table data was limited to 8 MiB, excluding temporary decode memory.
Unsupported packs, read failures and later resource reloads kept the
lazy path. The comparison uses Walk 5 G as the cold reference.

One GMA3150 walk at two chunks on `bb08085160` covered 744.34 blocks in
147.22 s of movement. The startup worker spent 422 ms preparing 114,432
glyphs in 4.37 MiB. The frame at 161.17 blocks took 88.49 ms with 11 µs
of prepared lookups and no lazy load. Walk 5 G took 385.53 ms including
312.50 ms of lazy loading there. Retain the existing DX9 startup path.

| Moving metric | Walk 5 F | Walk 5 G | Walk 6 G |
| --- | ---: | ---: | ---: |
| FPS / mean frame, ms | 20.38 / 49.06 | 20.57 / 48.61 | 20.05 / 49.87 |
| Median / p95 / p99, ms | 45.52 / 75.30 / 97.78 | 46.81 / 74.59 / 90.49 | 47.28 / 75.41 / 91.60 |
| Frames / episodes over 100 ms | 28 / 18 | 11 / 9 | 10 / 8 |
| Frames over 150 / 200 ms | 16 / 5 | 4 / 3 | 3 / 1 |
| Episodes above twice the local median | 16 | 5 | 4 |
| Excess above 100 ms, summed ms | 2,051 | 699 | 359 |
| Worst interval, ms | 424.36 | 385.53 | 265.35 |

An episode groups consecutive qualifying frames. Use the 20 preceding
and 20 following valid moving intervals for each local median, excluding
the frame being tested. Sum `max(gap_us - 100000, 0)` and convert to ms
for the excess metric. These intervals measure completion on the client.
Actual scanout and driver-internal transfers are unobserved.

All three Walk 6 frames over 150 ms had seven compact locks on a live page.
The other 95 frames with compact updates used one to four locks each.
The three account for 309 of 359 ms excess. The correlation suggests a
managed-page first-use stall. The exact cause inside the driver is unknown.

| Blocks | Frame ms | Compact tiles / locks | DrawIndexedPrimitiveUP ms | Present ms |
| ---: | ---: | ---: | ---: | ---: |
| 225.81 | 265.35 | 15 / 7 | 121.98 | 40.84 |
| 241.69 | 184.28 | 13 / 7 | 78.68 | 2.73 |
| 706.92 | 159.48 | 8 / 7 | 94.46 | 0.96 |

There were 1,974 staged conversions and 425 synchronous conversions.
The 387 frames with synchronous work accounted for 2.31 of 2.63 s in
the upload queue. Geometry preparation before packing took 1.70 of
1.87 s in synchronous conversion. Worker conversion elapsed time was
2.93 s and can overlap rendering. Admission hit the time budget on 202
passes, including 175 with synchronous work. The oldest mesh waiting
at frame end reached 863 ms. The raw pool peaked at 32.49 of 48 MiB.

The prior G walk had 266 synchronous conversions. Weather in earlier
captures represents world state. With precipitation disabled, the client
omits particle and precipitation geometry but can still use weather
levels for lighting and sky. The difference in mean FPS between the
two walks cannot be attributed to precipitation from these recordings.

### Walk 7 results

H grouped sparse writes to the compact page, targeting five locks per
frame and writing only dirty texels. I also translated solid vertices
while copying groups into a section. Both vertex processing paths kept
local translucent input until the alpha plan was built.

One moving interval per arm on the N455 and GMA3150 at two chunks,
1024x600, exclusive, 16-bit, SWVP, VSync off. Each walk lasted about
147.5 s. The client weather option was off, the world was dry and the
weather pass received zero precipitation quads and issued zero draws.

| Moving interval | G | H | I |
| --- | ---: | ---: | ---: |
| Distance, blocks | 744.1 | 745.0 | 744.5 |
| FPS | 19.37 | 20.36 | 20.72 |
| Mean frame, ms | 51.62 | 49.12 | 48.27 |
| p95 / p99, ms | 81.19 / 93.55 | 74.28 / 88.39 | 74.10 / 90.03 |
| Worst frame, ms | 258.75 | 263.77 | 263.00 |
| Frames above 100 ms / consecutive episodes | 11 / 7 | 6 / 5 | 12 / 5 |
| Total excess above 100 ms, ms | 353 | 197 | 353 |
| Staged conversion, ns per output vertex | 519 | 533 | 467 |
| Staged submission to install, mean ms | 43.49 | 39.58 | 38.66 |
| Staged ready to install including admission, mean ms | 112.87 | 87.70 | 93.23 |
| Peak retained capacity, MiB | 33.72 | 32.49 | 32.49 |
| Peak process RSS over capture, MiB | 719 | 698 | 683 |

I is the next control. Each pass installed 1,975 staged sections with
about 5.52 million output vertices. I reduced worker conversion time
per vertex by 12.5% versus H and won 43 of 46 nonempty 16-block intervals.
This work overlaps rendering. Waiting for admission increased versus H.
The 48 MiB budget never forced a fallback and the queues drained each time.

Sparse grouping changed two frames in H and one in I. G had one 233 ms
interval with seven managed updates on an existing compact page. I reduced
nine runs to five on one frame which also allocated a main page. Keep
collecting these events. The sample cannot establish the average FPS effect
of grouping. In I, seven consecutive frames of 106–144 ms near blocks 11–15
preceded compact page creation and had no texture uploads. Track recurrence
separately from the first draw.

All three maxima coincided with the first seven cells on a 2048-square
compact page near blocks 21–27. Allocation and clearing took 14–16 ms.
The dynamic draw calls took 182, 181 and 80 ms respectively. In I another
99 ms appeared in the translucent pass. The CPU timers show where the
thread waited. They cannot identify the driver's internal transfer or
prove the translucent workload became more expensive.

### Walk 8 results

J replaced the managed compact page used in I with a default-pool page
cleared once using ColorFill. Dirty runs went through UpdateSurface with
at most 512 KiB of staging storage. Unsupported creation or upload retried
the current layout through the managed path before drawing.

One N455/GMA3150 walk per arm at two chunks on f5309992aa, 1024x600,
16-bit exclusive SWVP. No invalid moving intervals. Weather rendering
was off and the weather pass issued zero draws. The world was rainy
during part of I and throughout J. I already had a compact page at
capture start. Reaching the starting point through the base can load it.

| Moving interval | I | J |
| --- | ---: | ---: |
| Distance, blocks | 744.50 | 744.04 |
| Duration, s | 148.10 | 148.56 |
| FPS / mean frame, ms | 19.74 / 50.67 | 20.79 / 48.11 |
| Median / p95 / p99, ms | 47.17 / 80.27 / 110.02 | 45.96 / 73.44 / 85.44 |
| Frames / episodes over 100 ms | 42 / 13 | 4 / 3 |
| Frames over 150 ms | 5 | 0 |
| Excess over 100 ms, total ms | 1,244 | 57 |
| Worst frame, ms | 291.78 | 123.28 |
| Staged completions / synchronous installations | 1,975 / 397 | 1,975 / 382 |
| Mean staged backlog to installation, ms | 89.58 | 78.77 |
| Mean staged submission to installation, ms | 37.38 | 36.88 |
| Mean backlog to immediate VB, ms (samples) | 68.58 (1,494) | 59.42 (1,414) |
| Peak raw capacity, MiB | 32.49 | 33.06 |
| Peak RSS over capture, MiB | 804 | 712 |
| FPS after stopping movement | 17.72 | 18.69 |

The previous cluster of long frames at blocks 11–15 did not recur.
I had 30 intervals above 100 ms before block 70. Its worst frame at
65.64 blocks had no compact allocation. After block 70 the FPS values
were 20.58 and 21.32 respectively. Walk 7 I reached 21.35 there.
Different starting residency and unrelated spikes prevent attributing
the average FPS or RSS differences to the page policy.

J used the streamed page continuously from the first allocation through
capture end, with no managed retries. Allocation including clear took
54.43 ms. The first frame at 26.26 blocks lasted 123.28 ms. Including
the following 123.27 ms frame gives 246.55 ms against 347–356 ms in
the three cold Walk 7 runs. Across five frames this narrows to 507 ms
versus 521–559 ms. First-use peak reduction is the strongest finding.
During movement all 132 strip updates together took 59.48 ms. The nine
runs near block 242 took 3.60 ms in one 96.75 ms frame. Keep J as control.

In J the input queue hit the worker limit 86 times, including 19 frames
that admitted nothing. Those frames started with 7.33 MiB reserved on
average and installed all 235 previously submitted sections by frame end.
I had 20 such frames and 215 installations. The captures do not identify
which results were ready at the earlier admission check.

### Walk 9 results

J held the entire staging reservation through result consumption.
K credited unused bytes after conversion and input recycling. Both
retained the 8 MiB staging budget and 64 slots.

Both GMA3150 captures on 2d1f4d9067 started with no compact texture,
two chunks at 1024x600, 16-bit exclusive SWVP, dry weather. Both used
the streamed page through the end without a fallback. First use at
26.82 / 26.88 blocks took 79.10 / 77.38 ms for the whole frame. Page
creation took 1.71 / 0.92 ms, of which ColorFill took 0.22 / 0.15 ms.
The larger allocation time from Walk 8 did not recur.

| Moving interval | J | K |
| --- | ---: | ---: |
| Distance, blocks | 742.14 | 745.43 |
| FPS / mean frame, ms | 19.42 / 51.49 | 19.10 / 52.35 |
| Median / p95 / p99, ms | 49.91 / 80.52 / 95.03 | 49.89 / 83.56 / 100.55 |
| Frames above 100 ms / episodes | 13 / 10 | 34 / 13 |
| Worst frame, ms | 148.80 | 160.36 |
| Staged installations / synchronous conversions | 1,975 / 272 | 1,974 / 393 |
| Worker-full stops / frames with no admission at those stops | 87 / 15 | 56 / 0 |
| Mean staged wait for admission, ms | 53.17 | 40.68 |
| Mean staged submission to installation, ms | 38.94 | 47.36 |
| Mean staged backlog to installation, ms | 92.11 | 88.03 |
| Mean backlog to immediate VB, ms (samples) | 77.99 (1,363) | 70.76 (1,514) |
| Peak raw storage, MiB | 32.49 | 32.49 |
| Peak RSS sample, MiB | 716 | 707 |
| Stationary tail FPS | 17.92 | 18.58 |

K reduced charges for 1,969 of 1,975 consumed results. On 393 admissions
the original charges of concurrent jobs exceeded 8 MiB, peaking at
14.10 MiB. Actual reservations stayed below 8 MiB. The frame balance of
consumed and still-pending results suggests peaks of 22 and 28 jobs.
K installed one fewer staged result due to a stale ticket. Both queues
drained. Neither run triggered pressure compression.

Keep J as the control. The shorter admission wait with K was partly
offset by longer time from submission to installation. Its worst waiting
age of 856 ms near block 389 coincided with repeated synchronous updates
consuming the automatic time budget. Waiting age can include replacements
that will never be installed.

The extra long frames are concentrated between blocks 148 and 180.
There were 2 versus 23 frames above 100 ms there and 11 each elsewhere.
From 148 to 160 neither walk had staged or synchronous work or pending
terrain jobs, yet K had 14 frames above 100 ms. Static entity submission
and Solid both took longer. Outside 148–180 the p99 values were 93.79
and 94.22 ms. This post hoc split cannot rule out a regression. Walk 10
repeated both arms with static workload and CPU cycle counters.

## Reading the capture

- Version 16 has 44 game and 209 renderer fields. Check `hold_policy=pressure`
  in both arms and `block_decode=false` / `true` in A / B. Timed expiry and
  direct DISCARD fields were retired. The eight-second mark remains a
  reference for late returns only.
- `demand_prepare_us` and `demand_prepare_cycles` cover the synchronous
  region planning and shadow restoration inside `demand_us`, through page
  assembly before native VB creation. `worker_decode_cycles` accompanies
  `decode_us` on completed background page assemblies. Worker work can
  overlap rendering. `demand_compressed_bytes` and `worker_compressed_bytes`
  count the **output** bytes restored from compressed shadows on the eligible
  paths, excluding retained copies. Do not sum nested or concurrent costs.
- Version 15 has 44 game and 211 renderer fields. When `view_n` is one,
  decode `relative_{x,y,z}_mm`, `yaw_mdeg` and `pitch_mdeg` with
  `(u >> 1) ^ -(u & 1)`. Coordinates are offsets from the first world
  camera of this capture in thousandths of a block. Angles use thousandths
  of a degree. Compare yaw modulo 360 degrees. The client still records
  cumulative eye distance separately.
- `item_vb_n` counts upload attempts for resident items and frames.
  `item_vb_us` includes encoding and the mesh call. It nests under
  `item_prepare_us` inside `dynamic_convert_us`. These times overlap.
- The renderer reuses F3 stage times inside `encode_us`. `texture_us`
  groups lightmap, sprite animation and GUI patches. `terrain_cache_us`
  includes demand uploads. `terrain_plan_us` includes cold draws, also
  counted in `solid_draws`. `entity_pass_us` combines the entity, block
  entity and shared submit stages before translucent terrain. Later
  entity passes fall under effects. `index_upload_bytes` covers the frame.
  `solid_cycles`, `translucent_cycles` and `present_cycles` are thread
  cycle deltas around the corresponding passes, zero if unavailable.
  Compare to elapsed time on the same machine. They do not measure GPU
  execution or distinguish every source of waiting.
- Version 14 has 41 game and 185 renderer fields. Check `direct_discard`
  in graphics marks for device eligibility. `vb_direct_*` is a subset of
  arrivals. Calls count logical page uploads. The stage totals and peak
  lock time per page include a possible retry. `vb_discard_n` and
  `vb_discard_bytes` count successful dynamic uploads. The gauge
  `vb_discard_live_bytes` tracks payload held by live mesh objects, not
  driver allocation size. `vb_discard_fallback_n` counts driver rejections
  that led to a static retry. `sync_apply_us` covers CPU installation and
  releasing the previous revision, before the new page upload.
- Version 13 has 41 game and 171 renderer fields. Command names stay
  unchanged. Check `hold_policy=timed` for A and `hold_policy=pressure` for B.
  Both use the same `hold_limit`. `reference_hold_ms` gives the 8 s threshold
  for `held_late_return_bytes`, a subset of renewed graph reachability.
  `held_overflow_scans` counts pressure scans that required ordering.
  `demand_expired_bytes` and `prefetch_expired_bytes` are subsets of the
  corresponding pruned bytes and isolate reuploads after timeout in A.
- Version 12 has 41 game and 167 renderer fields. `arm` is `walk_base` or
  `walk_keep`. Check `hold_limit`, `hold_ms`, `ready_charge` and `mesh_budget`.
  `prune_scans`, `prune_us` and `prune_bytes` cover the visibility check and
  releases. `held_n` and `held_bytes` are snapshots on scan frames only.
  `held_return_bytes` counts renewed graph reachability, which does not
  guarantee a draw. `held_expired_bytes` and `held_denied_bytes` distinguish
  expiry from lack of room. The control has zero allowance.
- `demand_pruned_bytes`, `demand_evicted_bytes`, `demand_reset_bytes` and
  `demand_other_bytes` classify successful demand uploads by recorded history
  of the current section revision. Other includes first or unknown uploads.
  `prefetch_pruned_bytes` tracks background recovery after a prune.
- `vb_calls`, `vb_peak_us` and `vb_cycles` cover terrain upload attempts.
  `vb_create_us`, `vb_lock_us`, `vb_copy_us` and `vb_unlock_us` split time
  inside an upload. `vb_arrival_us`, `vb_compact_us`, `vb_prefetch_us` and
  `vb_demand_us` split the same work by source. Driver calls can include
  waiting. `demand_us` already includes `vb_demand_us`.
- Version 11 identifies the command as `arm=walk_base` or `arm=walk_reuse`
  throughout the capture. The frame fields are unchanged from version 10.
- Version 10 records 41 game and 143 renderer fields. `staging_limit`,
  `staging_slots` and `staging_single` identify the limits. `stage_jobs_peak`
  is the largest outstanding count on successful submission in the frame.
  `stage_room_bytes_n` and `stage_room_slots_n` classify admission stops
  with slots taking precedence if both limits bind. `stage_room_required_peak`
  is the highest current reservation plus the next charge on a byte stop.
  `ready_advanced_n` still uses the common 8 MiB reference even in L.
- `staged_over100_n`, `staged_over250_n` and `staged_over500_n` count
  staged CPU installations exceeding those backlog-to-installation delays
  in milliseconds. `staged_queue_max_us` measures submission to worker
  start. `waiting_discard_n` and `waiting_discard_max_us` cover tracked
  meshes removed at backlog merge. `live_encoded_bytes` measures installed
  vertices using each native stride before compression, excluding padding,
  spare capacity, metadata and queued results.
- `static_sections`, `static_vertices` and `static_draws` measure resident
  static block entity submissions. `static_cycles` covers the entire pass,
  including setup, builds and fallbacks, when thread cycles are available.
- Version 9 records 41 game fields and 128 renderer fields. Graphics marks
  include `compact_state`, `compact_slots` and `ready_charge`. Creation,
  ColorFill and staging times for successful page creation are respectively
  `stream_create_us`, `stream_clear_us` and `stream_stage_us`, included in
  `stream_page_us`. Staged `convert_us` now includes input recycling and
  charge adjustment in both arms.
- `ready_charge_n` counts consumed results from this capture, including
  stale ones. `ready_before_bytes` and `ready_after_bytes` sum original
  and final charges for these results. `ready_credit_n` counts reductions.
  `ready_charge_peak` and `ready_nominal_peak` give the maximum actual
  reservation at admission and the sum of original charges for concurrent
  jobs in this run, reported when the corresponding results are consumed.
  `ready_advanced_n` counts admissions whose concurrent original charges
  exceeded 8 MiB. This is a measure of overlap under K's schedule, not an
  estimate of the exact number of frames saved.
- Version 8 records 41 game fields and 118 renderer fields. `stream_page`
  identifies the requested policy. `stream_page_n` and `stream_page_us`
  count and time creation attempts including the clear within `compact_new_*`.
  `stream_restore_n` counts attempts to restore a previously streamed layout.
  `stream_strip_n`, `stream_strip_bytes` and `stream_strip_us` measure strip
  attempts within the patch totals, including the staging copy. The bytes
  represent source texels. `stream_fallback_n` counts managed retries and
  `stream_failure_code` reports the unsigned HRESULT if available, else zero.
  `stream_live` and `stream_staging_bytes` sample residency and logical
  staging size. A requested J with no creation event cannot test first use.
- Version 7 records 41 game fields and 108 renderer fields. `weather` in
  both graphics marks is the client option. `rain` and `thunder` remain
  block maxima of world levels. `weather_quads_n` and `weather_draws_n`
  count precipitation input quads and native draws in the weather pass.
  `compact_prepare_n` counts nonempty preparations, `compact_run_n` the
  original row runs and `compact_rect_n` actual lock attempts.
  `sparse_patch_n` counts locks under the new plan. `sparse_extra_bytes`
  is the nominal area of gaps included in those rectangles, in bytes.
  The driver may transfer a different amount. `sparse_fallback_n` counts
  plans that reverted to the row path. `sync_solid_n`, `sync_translucent_n`,
  `staged_solid_n` and `staged_translucent_n` count installed output vertices.
- Version 6 records 41 game fields and 97 renderer fields. `hex_glyphs`,
  `hex_bytes` and `hex_build_us` describe a successfully prepared table.
  All three are zero when unavailable. `hex_lookup_n` and `hex_lookup_us`
  cover prepared table probes, including misses. `unihex_us` still times
  lazy loads. These measurements exclude rasterization.
- For nonempty game upload passes `admit_before_n` sums lengths after
  merging arrivals and `admit_n` counts popped meshes, including empty ones.
  `admit_auto_us` sums auto budgets. The five remaining `admit_*` counts
  identify drain, worker capacity, time, count and byte stops. They add
  across passes. The same waiting mesh can contribute to multiple lengths.
- `waiting_n` and `waiting_oldest_us` sample tracked nonempty meshes still
  waiting at frame end. `dispatch_n`, `dispatch_wait_us` and `dispatch_max_us`
  measure backlog to admission for tracked meshes dispatched this frame.
  A newer revision resets the clock. Completions can occur on a later frame.
- Version 5 records 31 game fields and 92 renderer fields. `unihex_us` times
  lazy font table loads anywhere on the DX9 frame thread. It may overlap
  block entity preparation. `grouped_tiles` identifies the patch policy.
- `tile_n` counts cells and `tile_rect_n` counts patch attempts. Subtract
  `compact_tile_n` and `compact_rect_n` for main totals. `main_rect_peak`
  is the most patches to any one main page across the frame. The compact
  layout has at most one page. `tile_pack_us` covers sorting, strip allocation
  and row copies. `dynamic_tile_n` and `dynamic_rect_n` are the subset inside
  dynamic entity submission.
- In dynamic passes starting with pending tiles, `dynamic_bind_us` times
  stage-zero SetTexture calls and `dynamic_up_us` times DrawIndexedPrimitiveUP.
  Check `dynamic_up_n` before interpreting a zero. Buffered draws have no UP
  sample. These are nested CPU durations and include any driver waits.
- Version 4 records 30 game fields and 82 renderer fields. `main_pages`
  counts initialized shared main pages at each endpoint. `direct_pages`
  records the selected initialization path. `page_new_*` and `compact_new_*`
  count attempts and time, including failures. `page_new_bytes` is requested
  main page storage. Tile counters cover decode and patch calls for both
  layouts. `pixel_prepare_us` includes these operations and the cleanup of
  pending tiles. Independent picture atlases are outside this measurement.
- `dynamic_pixel_us` measures the subset inside dynamic entity submission.
  Compare with `dynamic_submit_us`, input vertices, draw calls and thread
  cycles. Missing cycle samples add zero. CPU elapsed time inside a DX9
  call may include driver waits. Nested timings overlap.
- `sync_existing_n` and `sync_pending_n` count synchronous conversions that
  replace known sections or queued submissions. Other synchronous conversions
  include staging rejections. `sync_repeat_n` counts repeat keys since the
  capture started or the column was last unloaded. It does not imply identical
  contents. `sync_bytes` counts output vertex bytes. `sync_pipeline_*` is
  the synchronous subset of `pipeline_*`. Subtract its time and count from
  the totals for the staged subset. The two maxima are reported separately.
  Direct edits outside the game backlog have no queue timestamp.

- Version 3 adds 12 DX9 fields. `pressure_selected` counts scheduled revisions,
  `pressure_skipped` counts unprocessed extras when a command arrived.
  `pressure_n`, `pressure_bytes` and `pressure_output_bytes` include stale
  work. `pressure_installed_n/bytes` count accepted revisions and their input
  bytes only. Scheduling and completion can fall in different frames.
  `deferred_pending_bytes` and `upload_reserved_bytes` sample queued edit
  work and admitted upload charges at frame end.
- `cooled_first_n/bytes` counts the first successful CPU read of each installed
  pressure output, `cooled_read_n/bytes` counts all such reads, both in original
  encoded bytes. These include page assembly even if a later upload is skipped.
  Old revisions still live at the end may be read later. The counters exclude
  ordinary fallback, initial world data and direct use of a resident GPU buffer.
- Version 3 samples available physical RAM, remaining commit and unreserved
  process address space in bytes alongside RSS every five seconds and at
  the final partial block. All three are zero if Windows could not report
  them. They cannot rule out shorter spikes or address-space fragmentation.

- Version 2 adds two overlapping latency measurements for nonempty meshes.
  Both begin on entry to the game upload backlog, after upstream meshing.
  `pipeline_n/us/max_us` covers completed CPU installations. The corresponding
  `resident_*` fields cover only complete immediate VB arrivals through the
  end of their native batch. Hidden, failed, partial or later demand uploads
  are excluded from this second population. Compare counts along with
  latency. Neither interval includes Present or GPU completion.
- Version 2 also records separate per-frame entity and TS spans. The block
  reports streaming sound channels, frames with a stream and static cache bytes.
  An active channel can be playing or waiting for decode. The static cache
  excludes streamed samples. Check the log for new decoder starts.

- `DX9 chunks suite` and `graphics` supply the version, arm, settings and ordered
  `fields` + `dx_fields`. Concatenate `frames` parts in block and part order.
  Each semicolon ends a frame and commas separate integer fields. Check row
  counts against `block`, including the last partial block.
- Use `gap_us` between completed frames, cumulative camera `distance_mm` and
  `shown`. Flags from bit 0 indicate unfocused, VSync, outside gameplay,
  missing limiter sample, missing cycle sample and first partial frame.
  Compare common route segments and report the stationary tail separately.
  Inspect entity count, weather, chunks and backlog before attributing spikes.
- `queue_us`, `convert_us` and `install_us` sum timings for applied staged sections.
  Installation spans submission to CPU publication, before GPU submission.
  `install_max_us` is the worst per frame. Worker and game-thread spans overlap.
  `shadow_us` is part of conversion. `sync_shadow_us` includes any immediate
  fallback compression. `send_us` includes time blocked publishing batches.
  `worker_ns` measures upstream meshing CPU where available (-1 otherwise).
  Use thread cycles within each machine only.
- Check retained storage admission by bytes and count over distance
  using `retained_*` and `fallback_*`. Compare `budget_used`, `mesh_cpu_bytes`, expanded 32-byte
  `decoded_mesh_bytes`, native `gpu_bytes` and RSS separately. They overlap.
  `pressure_*` includes completed background recompression even for stale results.
- `arrival_bytes`, `compact_bytes`, `prefetch_bytes` and `demand_bytes` separate
  successful VB submissions. `vb_us` times native creation including copies.
  `decode_us` covers background page assembly, including work later discarded.
  `decode_raw_bytes` counts retained input in those jobs.
- Evaluate median, p95, p99, long frames per distance, completed work, queue
  latency, drain after stopping and peak memory. A smoother walk with growing
  backlog needs investigation. One pair is exploratory.
