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

Solid2 B is the software-VP default. The three test-world captures each favor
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
to both arms. Opening the world, finishing or stopping the trial uses A.

Compare `edge_removed` (before coalescing), final submitted vertices, draws and
Solid + plan. `edge_tests` counts group bounds examined per sampled resident
frame and `edge_bytes` measures allocated resident box payload. The optional
`d3d9_solid_edge_index` span covers index construction during conversion.
