# DX9 translucent terrain trial

The default client draws the **spatial** implementation (B). Use the usual DX9
graphics setting, game folder and prepared resources. In the screenshot world,
use F2 from both ends of the honey/slime row, above the ice at grazing and steep
angles, and along the ice–honey–slime stack. Keep position, yaw, pitch, FOV and
resolution with the screenshots so the views can be repeated.

## Standing comparison on the Atom

1. Load the test save, allow streaming to settle, and stand where both water and
   transparent blocks fill the view. Keep the settings used for the 0.1 capture.
2. In chat run `/profiler start client ts_ab`. Keep the camera fixed for
   ten minutes. The client runs A B, B A, A B. Each implementation gets three
   100-second windows. A uses 0.1 page order and B uses the spatial plan. At
   each boundary the client rebuilds resident sections; only one layout occupies
   the device. Each measurement starts after at least 25 seconds of warmup,
   when the mesh and upload queues have drained.
3. The profiler saves one local `.hzperf` in the normal reports directory.
   Stopping early with `/profiler stop client` saves the partial capture.
   Both completion paths restore B. A normal `/profiler start client` in
   the distribution build records B alone. A second fixed view can be tested
   in a separate capture.

For analysis run `cargo run -p horizon-perf --example dx9_ts -- FILE.hzperf`.
The report prints each measured slot with its frame count, FPS, TS and Solid
wall ms/frame, then the median of the slot means per arm. It includes only
whole five-second render-thread blocks within a marked measurement. Missing
windows are visible in the report. Use all three measured slots per arm before
comparing medians. The schedule iterates the implemented arms; the reader
groups by the arm labels stored in each capture. Keep the original capture and
latest.log with the settings and view. DX9 pass wall time includes driver waits.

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

## Evidence before hardware retest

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
These are geometry and ordering checks. Hardware frame times and the four
original in-game views require the new capture and screenshots.
