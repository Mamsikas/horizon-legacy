# TZ 6 · DX9 server walk 1

This experiment compares CPU storage of converted terrain. The baseline is
`fa9104b379` (main after #12). In one previous Atom N455 walk at two chunks,
756 of 2,974 frames included a section conversion result, a synchronous update
or terrain VB traffic. This included 26 of the slowest 30 frames. Native VB
creation, lock, copy and unlock averaged 0.26 ms over the whole walk. Of
377 MiB submitted, 167 MiB arrived on frames with no new section result or
synchronous update. These correlations motivate separating reuploads and
CPU work. They cannot establish a cause for individual stalls.

## Procedure

Use the Win7 DX9 client. Keep the same display mode, nonbinding FPS limit,
VSync off, render distance (two on GMA3150), and route for both walks.
Wait for the starting area to settle before each command.

1. Enter `/profiler start client chunks_a`, walk the usual route for about
   150 seconds, then stand still at the end for 10 seconds and use `/profiler stop`.
2. Return to the same start outside the recording. Enter
   `/profiler start client chunks_b`, repeat the walk in the same direction,
   include the same tail and stop. Keep both files from `reports` and the log.
3. Rejoin the world before repeating A after B. The client rejects A while
   B owns any allocations or its staging jobs can still acquire them.

A runs main's shadow policy with the same counters as B. B shares the immutable
encoded allocation between upload and CPU storage. It skips byte shuffling,
LZ4 and later decompression on that path. The experiment starts with new work
and leaves already loaded sections as they are. Stopping restores the original
policy for new submissions. Live buffers expire naturally. Neither arm changes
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
