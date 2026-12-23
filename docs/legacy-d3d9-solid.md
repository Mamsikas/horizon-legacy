# DX9 terrain and frame pacing

## Main comparison

The renderer uses the actual VP mode selected by D3D9, including fallback.
The reference is `main` at `ae1211cb0b`, which already includes Entity.

| Area | Main | Software VP | Hardware VP |
| --- | --- | --- | --- |
| Solid | Fine ranges, plan cache, 512-vertex gap on software VP | Direct plan, face bands, edge and interior bounds, 128-vertex gap | Keep stable main ranges, plan cache and index buffers |
| Translucent terrain | Atlas pages and a honey-specific rule | Spatial order and conservative clipping at range ends | Same spatial order, exact reuse on eligible mesh updates |
| Mesh transfer | Original encoder and staging copies | Keep full vertices | Exact SSE2 packing on VS2, shared pending shadow and borrowed single-page uploads |
| Fullscreen | Windowed D3D9 chain | Native exclusive when both fullscreen options are active | Same |
| Frame pacing | Efficient by default, Precise optional | Efficient with conditional timer request, Precise optional | Same |

Software VP spends CPU time transforming submitted vertices. Its Solid path
trims back-facing ends and groups wholly outside the frustum, including at
most one interior split per packet. Outward rounding and conservative
fallbacks keep grazing faces. GPU processing benefits from stable buffers.
An earlier 310M control saved 0.033–0.054 ms per plan with reuse at both
two and nine chunks. Direct planning won all 12 moving GMA planning pairs
by 0.030–0.066 ms in the three scene medians. The final comparison tests
each combined policy. It cannot isolate the value of each individual change.

### Translucent geometry

The mesh builder partitions a section along up to three levels of separating
planes without cutting quads. The camera determines traversal order. Convex
outer faces follow the interior. Leaves order parallel layers across atlas
pages and batch compatible runs. Back-facing ranges may be skipped. Reuse
continues while the eye stays within the same ordering and facing intervals.
Software VP clips range ends against the current frustum on every draw.
The blend state, depth test and shared quad index buffer are unchanged.
Intersecting surfaces and nonparallel faces in one leaf can still sort
imperfectly. In the synthetic ray test, water under ice, flowing water
under ice and the mixed slime/honey/ice scene had no order inversions.
A row of four honey blocks still had inversions on 149 of 3,520 rays.
The test checks that all visible surfaces survive in each case.

For eligible HWVP section replacements, reuse requires bit-identical positions
and identical page lengths. The renderer reads all vertex attributes again.
A 4 MiB budget limits replay metadata. Packing tests the exact representation
and falls back to wider layouts as needed. Synchronous updates can share
encoded storage with the CPU shadow and borrow a single upload page.
Multi-page updates still follow the bounded batch path.

## Hardware results

The instrumented build `54078def16` ran both terrain policies in one client.
Entity, display handling and the limiter were common to both. The comparison
does not measure the difference between two standalone executables.
The release removes the trial commands and probes. To repeat the
comparison, use the protocol at the [HWVP test revision](https://github.com/Mamsikas/horizon-legacy/blob/54078def16dd7d062c8f6faac3b78b6c4e747cb6/docs/legacy-d3d9-solid.md#terrain-v9)
or the [earlier GMA test revision](https://github.com/Mamsikas/horizon-legacy/blob/2133e6d1fab9e91744f713d1af28ae6d88b9756c/docs/legacy-d3d9-solid.md).

The HWVP runs used 1366×768, 32-bit color, fog, four mip levels, exclusive
fullscreen and no VSync. The i7-640M / GeForce 310M used 100 Hz and FOV 90.
The M320 / Radeon HD 4570 used 60 Hz and FOV 70. Both reported nine
effective chunks. Selected distances were 16 and 9 respectively.

| GPU | Scene | FPS main → branch | Δ FPS | p95 ms | p99 ms | Δ game thread cycles/frame | Δ DX9 encode cycles/frame |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 310M | Walk | 102.16 → 105.64 | +3.40% | 16.32 → 15.66 | 21.11 → 19.64 | −1.84% | −1.55% |
| 310M | Mall | 129.07 → 133.44 | +3.38% | 11.40 → 10.56 | 13.55 → 13.09 | −3.72% | −0.23% |
| 310M | Warehouse | 89.95 → 89.90 | −0.06% | 15.06 → 14.85 | 18.31 → 18.21 | +0.69% | +1.61% |
| 4570 | Walk | 75.08 → 76.32 | +1.65% | 23.14 → 22.56 | 28.63 → 28.57 | −1.58% | −0.38% |
| 4570 | Mall | 84.00 → 89.23 | +6.23% | 17.12 → 15.02 | 19.31 → 16.78 | −6.71% | +0.37% |
| 4570 | Warehouse | 67.96 → 67.77 | −0.28% | 20.67 → 20.44 | 25.46 → 23.07 | +0.12% | +2.17% |

Each automatic scene used four adjacent pairs (AB BA AB BA), with 20 s
of warmup and 20 s of repeated camera turns and lateral movement per slot.
All 128 measured five-second blocks completed with no stale layouts, focus
loss, enforced caps, weather or in-block resets. FPS uses total frames over
elapsed time. Automatic percentiles are medians of block percentiles.
Reload work is separate. The 310M still had pending sections at the reload
checkpoint in both arms, so these runs cannot establish its full reload time.

Walk uses per-frame records through the first crossing of the shorter
cumulative distance, including streaming and slow frames. One live run per
arm limits precision. The 310M staged 7,281 sections in each run over 747.0
blocks, the 4570 staged 7,280 over 746.7. Mean frame time fell in 11 of 11
complete 64-block segments on the 310M and 9 of 11 on the 4570. Comparing
equal durations instead gave +2.94% over 145 s and +1.72% over 150 s.
Frames above 50 ms went from 12 to 6 and 3 to 3. Each run still had one
frame above 100 ms near block 520. All four coincided with 9.9–14.2 MiB
of mesh transfers. Radeon p99.9 increased from 36.5 to 37.2 ms.

### Submission and streaming

| GPU | Scene | CPU translucent ms | GPU translucent ms | CPU upload ms |
| --- | --- | ---: | ---: | ---: |
| 310M | Walk | 0.250 → 0.254 | 0.377 → 0.284 | 0.429 → 0.284 |
| 310M | Mall | 0.264 → 0.254 | 0.653 → 0.499 | 0.784 → 0.540 |
| 310M | Warehouse | 0.359 → 0.382 | 0.365 → 0.249 | 0.200 → 0.148 |
| 4570 | Walk | 0.401 → 0.454 | 0.572 → 0.458 | 0.460 → 0.318 |
| 4570 | Mall | 0.331 → 0.390 | 0.889 → 0.680 | 1.818 → 1.095 |
| 4570 | Warehouse | 0.422 → 0.522 | 0.512 → 0.438 | 0.383 → 0.241 |

Walk timings here use the common complete five-second windows. GPU figures
are sampled command-stream intervals. CPU and GPU work overlap.
In the Radeon warehouse, spatial order raised translucent draws from 162
to 493 and texture binds from 125 to 220 per frame. Submitted translucent
vertices fell from 78,952 to 44,352. DX9 encoding grew by 0.213 ms per
frame, including 0.099 ms in translucent submission. Encoding cycles rose
in all four pairs. End-to-end FPS varied from +1.45% to −1.29% by pair.
The 310M warehouse split two wins and two losses. Both malls improved
in all four pairs. Results support faster streaming and mall rendering
with a small warehouse CPU cost.

### Earlier software VP results

The final GMA3150 check covered startup only. These figures are from
`2133e6d1fa` on the N455 at 1024×600, 16-bit color and two chunks with
fog off. They use the same main reference and the software VP policy.
Walk covers the common 738.6 blocks.

| Scene | FPS main → branch | Δ FPS | p95 ms | Δ game thread cycles/frame |
| --- | ---: | ---: | ---: | ---: |
| Solid | 42.20 → 47.37 | +12.25% | 28.41 → 25.10 | −10.17% |
| Warehouse | 21.53 → 23.47 | +8.99% | 57.28 → 52.83 | −8.30% |
| Mall | 13.31 → 15.23 | +14.40% | 90.02 → 79.52 | −11.89% |
| Walk | 17.59 → 20.15 | +14.52% | 88.43 → 77.20 | −11.51% |

## Frame pacing

Each target and mode ran twice for 10 measured seconds after a 2 s warmup,
in mirrored order. Values are achieved FPS. Original uses main's Efficient
limiter. The new Efficient requests a 1 ms timer period after a late sleep.

| GPU | Target | Original | Efficient | Precise |
| --- | ---: | ---: | ---: | ---: |
| 310M | 30 | 30.00 | 30.00 | 25.00 |
| 310M | 60 | 55.83 | 60.00 | 50.03 |
| 310M | 100 | 84.76 | 99.76 | 99.17 |
| 4570 | 30 | 30.00 | 30.00 | 25.00 |
| 4570 | 60 | 54.27 | 59.95 | 51.07 |
| 4570 | 100 | 78.72 | 87.38 | 90.30 |

At 30 FPS the original limiter's p95 was about 40 ms on both laptops.
Efficient cut it to about 34 ms. At 100 FPS on the 310M, Efficient spent
about 69k cycles per limiter call versus 1,769k for Precise. The game
thread used 7.1% fewer cycles per second. On the 4570, uncapped performance
was about 92 FPS and Precise came closer to that ceiling with a 100 FPS
target. Keep Efficient as the default and preserve the user's choice.
The Win7 timer period affects the whole system. Thread cycles do not
measure machine power consumption.
