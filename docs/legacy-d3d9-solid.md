# DX9 Solid trial on software vertex processing

The three standing TS2 test-world captures measured 8.68–8.99 ms/frame in
`terrain solid` and 0.39–0.40 ms in `terrain indices/cold draws` with TS2
active (per-capture medians of three slot means, rounded). The server control
measured 25.44 ms, 0.89 ms and 15.44 ms in the Solid draw, Solid preparation
and entities intervals respectively. These are render-thread wall times on
the GMA3150. Both Solid arms use the accepted TS2 translucent path.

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
   for the upload backlog before marking the measurement interval. Normal
   play, cancellation and completion use A. For repeatability use three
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
