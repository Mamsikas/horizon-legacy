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

## Storage policy

A runs main's shadow policy with the same counters as B. B shares the immutable
encoded allocation between upload and CPU storage. It skips byte shuffling,
LZ4 and later decompression on that path. The experiment starts with new work
and leaves already loaded sections as they are. Stopping restores the original
policy for new submissions. Live buffers expire naturally. No arm changes
settings, geometry, visibility, the upload queue limits or when edits can display.

The 24 MiB cap counts capacity and allocation metadata for shared vertex
buffers until their last owner releases them. It is independent of render
distance and is separate from total process RSS. When above 20 MiB the existing
worker can compress one old revision at a time between bursts. Staged jobs,
ordinary deferred edits and active compaction take precedence. A replaced
section rejects a stale compression result. Full storage uses A's lossless
path immediately. Under sustained pressure B may have low coverage. Validate
that case independently at longer distances on HWVP.

## Reading the capture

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
