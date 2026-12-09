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
   play, cancellation and completion used A. Later builds restore Solid1 B. For repeatability use three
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
Solid1 B is the new software-VP default.

## Solid2 experiment

Use `/profiler start client solid2_abc` from the same stationary viewpoint and
settings. Each 9 min 45 s capture contains three windows per arm in the order
ABC, BCA, CAB. The client reloads the section meshes at each switch, warms
up for at least 25 seconds, and waits for the upload backlog to drain.
Use the existing analyzer, three captures in the test world and one on the
control server. Normal play resumes with Solid1 B on completion or early stop.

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
same windows. Solid2 has host geometry and scheduling coverage. Its frame
time on the target hardware remains to be measured.
