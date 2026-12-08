# DX9 translucent terrain trial

## TS1 results on the GMA3150

TS1 is the reference for the next experiment. All four client captures have six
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

## TS2 standing test

The experimental build uses TS2 on software VP during normal play. Use the same
DX9 settings, resolution, FOV, game folder and test world as TS1.

1. Stand at the saved TS1 view and allow the world to settle.
2. Run `/profiler start client ts2_ab` and hold the camera fixed for ten
   minutes. A uses the accepted TS1 spatial plan. B trims its offscreen draw
   ranges. The sequence is A B, B A, A B. Each 100-second slot reloads resident
   meshes and has a warmup of at least 25 seconds, extended until mesh and upload
   queues drain. Run three captures at the original view and one at the control
   server view for a repeat of the TS1 comparison.
3. The client saves a local `.hzperf` in `reports/`. Both automatic completion
   and `/profiler stop client` restore the experimental default. While measuring,
   one frame every five seconds is sampled for TS draws, texture binds, nonempty
   ranges and submitted vertices. These samples and the slot boundaries are
   recorded in both the capture and the normal client log. The full DX9 device
   diagnostics remain available in developer builds.
4. Outside the standing capture, pan past both screen edges over the water and
   the row of blocks. Check that surfaces stay visible as they enter the view.
   Use F2 for a repeatable discrepancy.

Run `cargo run -p horizon-perf --example dx9_ts -- FILE.hzperf` to print
the measured slots, TS and Solid wall time, pooled FPS and sampled workload.
Only complete five-second render-thread blocks within the measured windows
contribute to timing. The sampled counters describe individual measured frames.
DX9 pass wall time includes driver waits.

The original `/profiler start client ts_ab` still compares 0.1 to TS1. The
experiment name is embedded in new captures. An unmarked profile is an ordinary
baseline. On hardware VP, TS2 uses TS1 geometry and submission.

## TS2 range trimming

On software VP, mesh conversion indexes the exact TS1 output in up to 64
bounding boxes per section, with at least 16 quads per full group. Small sections
keep the TS1 path. On view changes, the renderer tests the ends of each existing
draw against the padded camera frustum. It shortens or omits a range only when
the entire corresponding group is outside. An invisible hole inside a draw stays
in the range. This preserves the order of every onscreen triangle and bounds the
number of draws by TS1. Moving or rotating the camera or changing its projection
invalidates cached results. Edits create a new plan with its own empty cache.
The tradeoff is extra CPU mesh metadata and bounds tests for changing views.

In the CPU test of a 16×16 double-sided sheet, a view covering four strips
submits 256 vertices in one draw versus 1,024 in one draw for TS1. This
measures the input to software vertex processing. The TS2 hardware timing is pending.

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
