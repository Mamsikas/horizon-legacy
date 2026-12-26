# TZ 6 · DX9 server walks

This experiment compares CPU storage of converted terrain. The baseline is
`fa9104b379` (main after #12). In one previous Atom N455 walk at two chunks,
756 of 2,974 frames included a section conversion result, a synchronous update
or terrain VB traffic. This included 26 of the slowest 30 frames. Native VB
creation, lock, copy and unlock averaged 0.26 ms over the whole walk. Of
377 MiB submitted, 167 MiB arrived on frames with no new section result or
synchronous update. These correlations motivate separating reuploads and
CPU work. They cannot establish a cause for individual stalls.

## Walk 1 results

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

## Walk 2 procedure

Use the Win7 DX9 client. Keep the same display mode, nonbinding FPS limit,
VSync off, render distance (two on GMA3150), audio settings and route.
Run C first and then B. Start each capture from a fresh connection, after
roughly the same time in the loaded starting area.

1. Enter `/profiler start client chunks_c`, walk the usual route for about
   150 seconds, then stand still at the end for 10 seconds and use `/profiler stop`.
2. Return to the start outside the recording and rejoin. Enter
   `/profiler start client chunks_b`, repeat the walk in the same direction,
   include the same tail and stop. Keep both files from `reports` and the log.
3. The client rejects a new walk while a previous run still owns allocations
   or staging jobs can acquire them. `/profiler start client chunks_a` remains
   available for a separate main control.

C keeps B's storage policy. B waits up to 2 ms after the first conversion to
form a batch and has room for two batches of results. C publishes individual
results immediately into a channel sized for the existing 64 job permits.
Each permit stays with its result. Both keep the 8 MiB input charge limit,
validate tickets on the render thread and share the same per-frame arrival
batching. Compare publication delays, bursts of uploads and tail frames.
The 4.93 seconds in B include worker waits that overlap gameplay.

## Walk 2 results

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

## Walk 3 procedure

Use the Win7 DX9 client at two chunks on the GMA3150. Keep the same VSync,
FPS limit, weather where possible and other settings. Use a fresh connection
at the same starting point per capture. Start the command, remain still for
about 10 s, walk the same route in the same direction, stand for about 10 s,
then run `/profiler stop`. Save all three profiles and the client log.

| Order | Command | Raw limit / pressure threshold | Old revisions per quiet frame |
| --- | --- | ---: | ---: |
| 1 | `/profiler start client chunks_d` | 24 / 20 MiB | Up to four |
| 2 | `/profiler start client chunks_c` | 24 / 20 MiB | One |
| 3 | `/profiler start client chunks_e` | 48 / 44 MiB | One |

Compare D and E separately against C. D checks whether small old sections
can be compressed fast enough to absorb bursts. The oldest is always eligible
even above 256 KiB. Extra sections must fit both the 256 KiB total and the
excess above threshold. The worker checks the command queue between sections
and leaves skipped revisions eligible. The whole group uses one job and one
result slot. The regular edit queue still takes priority.

E tests how much compression and decoding can be avoided with more RAM.
The limit is a ceiling on shared allocations, with no up-front allocation.
C peaked at 33.20 MiB of live vertex data expressed in the full 32-byte layout.
This excludes queued results and capacity slack. The 8.56 MiB of fallback
traffic in C accumulated across 24 frames and cannot size the pool on its own.
The extra memory should be justified by lower work or better latency without
worse tail frames, backlog or low system headroom. Check larger distances
separately on HWVP before choosing a default.

## Walk 3 results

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

## Walk 4 procedure

Compare E and F on GMA3150 at two chunks. **Start a fresh client process
for each arm.** Reconnecting alone can keep the shared pixel atlas warm.
Use the same starting location, avoid visiting the route first, and
keep the same settings and similar time at the starting point.

1. Start `/profiler start client chunks_e`. Wait about 10 s, walk the usual
   route, wait about 10 s, run `/profiler stop` and save the log and profile.
2. Fully exit, restart the client and repeat with `/profiler start client chunks_f`.
   Save the second log separately.

Both use streamed delivery and 48 / 44 MiB retention. F initializes new
main pages of the shared HUD and entity atlas with transparent black
directly in the managed texture. This avoids a temporary RGBA buffer and
a complete channel conversion. Compact page initialization, tile placement,
sampling, geometry and upload priorities are unchanged. Existing pages
are left alone. Compare the number and size of new pages and their time
per MiB. A run with zero new pages cannot validate this change.

## Walk 4 results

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

## Walk 5 procedure

Use a **fresh client process for each run**, with the same two-chunk
settings and route. Start at the usual point without visiting the route
first. Save each profile and its matching client log.

1. Run `/profiler start client chunks_f`. Wait about 10 s, walk the route,
   wait another 10 s and use `/profiler stop`.
2. Exit the client completely and repeat with `/profiler start client chunks_g`.

Both arms use streamed delivery, 48 / 44 MiB retention and direct page
clears. G sorts pending writes by physical page, row and column and submits
adjacent cells in a single rectangular patch. The scratch strip is bounded
to 512 KiB and released after the upload batch. Allocation failure falls
back to single writes. The same cells and gutters are updated in the same
frame. Page placement, eviction, draw order and upload quotas are unchanged.
Check newly visible items, signs and HUD textures for missing or stale pixels.

Compare frames with similar tile counts and distance. Check the number of
rectangles, time in native calls, packing overhead, total frame tails,
section latency and memory together. Count the 161-block spike in full
route statistics and report it separately as well.

## Walk 5 results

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

## Walk 6 procedure

Run **one** fresh launch on the same GMA3150, two chunks. Use
`/profiler start client chunks_g`, wait about 10 s, walk the usual route,
wait another 10 s, then `/profiler stop`. Save the profile and the log from
startup. Check the signs around the usual hitch for missing or shifted text.

Use the G recording from Walk 5 as the cold reference. This build prepares
the default font's first active Unihex fallback on the existing menu resource
worker after DX9 selection. This happens before any profiler command, for
every arm. Switching arms or reconnecting cannot reproduce the old baseline.
The terrain and tile policies stay at G. Check preparation time and memory
alongside the lookup count near the sign. A run without a lookup cannot
establish the benefit.

The table stores only populated codepoint pages and original-width rows.
Glyphs keep their provider order, filters, width overrides and ordinary
on-demand placement. The table belongs to the font's resource generation.
The trial retains up to 8 MiB of table data including index capacity, even
when a session never needs it. Temporary archive and decode memory is extra.
Missing DX9 confirmation, unsuitable packs and failed reads retain the
lazy path. Resource reloads outside this startup path also remain lazy.

## Walk 6 results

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

## Walk 7 procedure

Use one build on GMA3150 at two chunks, unchanged settings and route.
Make three fresh client launches. At the same starting point use the
corresponding command, wait about 10 s, walk for roughly 150 s, wait
10 s at the finish and use `/profiler stop`. Preserve each profile and
startup log. Avoid visiting the route before the capture.

| Command | Comparison |
| --- | --- |
| `/profiler start client chunks_g` | Walk 6 control with the new counters |
| `/profiler start client chunks_h` | G plus sparse writes on the existing compact page |
| `/profiler start client chunks_i` | H plus fused solid assembly on the worker and synchronous paths |

H tries to keep the page within five locks per frame, including earlier
preparations. This is an empirical target. Greedily join nearby runs
by added area, with up to seven tiles per batch, 512 KiB packing space
and 24 extra cell areas per preparation. Decode before locking. Each
ordinary managed lock covers one bounding rectangle. Only dirty tiles
are written, using the runtime pitch. Unchanged gaps retain their texels.
Ineligible pages, oversized plans or failed packing reservations use G.
A failed write leaves all updates queued. Keep the same UVs, uploads per
frame, texture sizes and draw order. Check entity textures for stale cells.

I translates solid vertices while copying the groups into the section.
SWVP builds edge and face metadata from local groups and measures cluster
bounds from the translated copies. HWVP keeps its original packet and
index policy. Both paths preserve the local translucent input until the
alpha plan is built. The same admission and storage budgets apply in G/H/I.
Compare conversion time by vertex count, backlog age and frame intervals.
Compare texture stalls at similar update counts and inspect the same route
segments. A walk without large compact updates cannot validate H.

## Walk 7 results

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

## Walk 8 procedure

Run I and J on the same build at two chunks on GMA3150. For each command,
launch the client afresh, start at the same point before visiting the route,
wait 10 s, walk the usual route for about 150 s, wait 10 s at the finish
and issue `/profiler stop`. Keep both profiles and logs. After stopping J,
optionally switch away from exclusive fullscreen and back to check the
textures of nearby objects. Keep this switch outside the measured walk.

| Command | Compact page |
| --- | --- |
| `/profiler start client chunks_i` | Walk 7 control with a managed texture |
| `/profiler start client chunks_j` | Same layout with a default-pool texture and explicit strip uploads |

J clears the page once with ColorFill. It sends contiguous dirty runs
through UpdateSurface with a system-memory staging surface bounded by
512 KiB. Seven 130-square cells transfer 473,200 bytes of pixel data.
Both arms retain the same 16 MiB texture capacity, filtering, draw order
and geometry. Main pages still use managed storage. A late beam fallback
uses the main layout after compact uploads. Device reset releases the
default-pool page and the next preparation restores every current cell.
Unsupported creation or upload retries the entire current layout through
the managed path before the draw. A live streamed layout survives capture
stop, so restart before crossing arms.

Verify that J actually used a new streamed page and stayed on it. Compare
the whole first-use frame and its neighbors, subsequent update spikes,
100 ms episodes, p95, p99, worker and admission times, RSS and the post-walk
stationary interval. A lower cost in one API call can hide a later stall.

## Walk 8 results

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

## Walk 9 procedure

Use separate launches of the same build on GMA3150 at two chunks. If
possible, log out at the starting point before each launch. Check the
atlas tag in the start notice. Prefer the same state for both walks.
A managed atlas on both starts still allows a queue comparison. Avoid
forcing a reset during the test. Wait 10 s after starting, walk the
usual route for about 150 s, wait 10 s and use `/profiler stop`. Save
both profiles and logs.

| Command | Reservation lifetime |
| --- | --- |
| `/profiler start client chunks_j` | Keep the full charge until result consumption |
| `/profiler start client chunks_k` | Credit unused bytes after converting and recycling input |

K keeps the initial charge and the same 8 MiB and 64 job limits. It
counts the shared allocation once, including unused capacity, and
reserves for the result, packet storage, bounds, alpha plan and other
metadata. Untracked allocations, failed conversions and estimates above
the initial charge keep the entire reservation. A job keeps its slot until
its result is consumed or discarded. Revisions, ordering, synchronous
edits, per-frame budgets and the separate 48 MiB retention cap stay
unchanged. Both arms use J's page policy on new compact pages.

Compare worker-full stops with zero admissions, admission latency, staged
installation times and queue age alongside p95, p99, long-frame episodes,
FPS and RSS. Check the stationary tail, upload volumes and queue drain.
Earlier admission could increase competition on the Atom or produce
larger installation bursts.

## Walk 9 results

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
and 94.22 ms. This post hoc split cannot rule out a regression. Repeat
both arms and compare static workload and CPU cycles on this segment.

## Walk 10 procedure

The original 8 MiB staging allowance dates to 16ddf30f46. The shared
64-job limit in 6dd98162dc stops small tasks from exhausting channel
slots first. The initial charge is 192 bytes per input vertex, 64 bytes
per block entity and 1,024 bytes per section. It accounts for simultaneous
input, conversion and output. The separate 48 MiB shadow ceiling comes
from Walk 3. None of these values is a device limit.

| Command | Aggregate staging allowance | Charge after conversion |
| --- | ---: | --- |
| `/profiler start client chunks_j` | 8 MiB | Full |
| `/profiler start client chunks_k` | 8 MiB | Credit unused bytes on retained results |
| `/profiler start client chunks_l` | 16 MiB | Full |

Compare K and L independently with J. The larger ceiling in L covers
the 14.10 MiB concurrent nominal peak observed in K with some headroom.
It applies only during this experiment. All arms preserve the same
8 MiB individual job eligibility, 64 slots, immediate edits, time budgets
and 48 MiB retained storage. Capture admission and publication tails,
worker competition, total frame intervals, RSS and available memory.
A lower stop count alone is insufficient to select a policy.

Use the same server route with a fresh launch at the starting point
for each capture. Check the atlas state and keep settings constant within
each set. Wait about 10 s after starting, walk the route, wait 10 s and
use `/profiler stop`. Keep the profiles and logs. Run K, L, J on the GMA
at two chunks first. For wider HWVP validation use the server's effective
radius on the GT 310M and HD 4570. Rotate the starting arm between
machines. Use the same HWVP machine at a second radius to isolate distance.
Use effective terrain distance in the graphics marks. Testing beyond the
server's cap needs a world or server that supplies those chunks.

## Storage policy

A runs main's shadow policy with the same counters as B. B shares the immutable
encoded allocation between upload and CPU storage. It skips byte shuffling,
LZ4 and later decompression on that path. The experiment starts with new work
and leaves already loaded sections as they are. Stopping restores the original
policy for new submissions. Live buffers expire naturally. No arm changes
settings, geometry, visibility, the upload queue limits or when edits can display.

The cap counts capacity and allocation metadata for shared vertex
buffers until their last owner releases them. It is independent of render
distance and is separate from total process RSS. Above the pressure threshold,
the existing worker can compress old revisions between bursts. Staged jobs,
ordinary deferred edits and active compaction take precedence. A replaced
section rejects a stale compression result. Full storage uses A's lossless
path immediately. Under sustained pressure B may have low coverage. Validate
that case independently at longer distances on HWVP.

## Reading the capture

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
- Check B admission by bytes and count over distance using `retained_*` and
  `fallback_*`. Compare `budget_used`, `mesh_cpu_bytes`, expanded 32-byte
  `decoded_mesh_bytes`, native `gpu_bytes` and RSS separately. They overlap.
  `pressure_*` includes completed background recompression even for stale results.
- `arrival_bytes`, `compact_bytes`, `prefetch_bytes` and `demand_bytes` separate
  successful VB submissions. `vb_us` times native creation including copies.
  `decode_us` covers background page assembly, including work later discarded.
  `decode_raw_bytes` counts retained input in those jobs.
- Evaluate median, p95, p99, long frames per distance, completed work, queue
  latency, drain after stopping and peak memory. A smoother walk with growing
  backlog needs investigation. One pair is exploratory.
