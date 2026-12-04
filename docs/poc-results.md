# Overlay Bench and the proof of concept

The benchmark app the player grew out of, and what it measured on an AXIS P3265-V (ARTPEC-8,
AXIS OS 12.11). It is still built with the player and installed with `.\deploy.ps1 overlaybench`.

## Use

```
.\build.ps1      page (Node) + binary and package (Docker) into build\*.eap
.\deploy.ps1     installs on the camera of camera.env and starts the app
node scripts/bench.mjs all --seconds=60            every mode, one result row each
node scripts/bench.mjs e1-gpu,e1-cpu --seconds=600 the 10 minute runs the plan asks for
cd ui; npm run dev                                 the page at http://localhost:5175 against the camera
```

The page on the camera: `https://<camera>/local/overlaybench/ui/`. The host script pulls the RTSP
stream during a run (its own small client in `scripts/rtsp.mjs`, no ffmpeg needed), and writes
`results/<time>-<mode>.json` (summary, every second, the stream) and a row in `results/results.csv`.

## Modes

| Mode | Experiment | What it does |
| --- | --- | --- |
| `idle` | baseline | No overlay, only the load of the camera |
| `e1-gpu` | E1 | Animated full picture drawn by the GPU straight into the overlay buffer (dma-buf as framebuffer) |
| `e1-cpu` | E1 | The same written by the CPU into the overlay buffer |
| `e2-rgba` | E2 | A new RGBA picture uploaded as a texture every frame |
| `e2-yuv` | E2 | A new luma plane and half-size chroma plane every frame, converted in a shader |
| `GET api/caps` | E3 | GPU, OpenGL ES, compressed texture formats, OpenCL, overlay buffer format |

## Layout

```
src/main.rs    routes (see the list at its top), results file
src/bench.rs   the modes, the frame loop, the per-second line
src/axo.rs     Axoverlay 2 (libaxoverlay2.so.2)
src/gl.rs      EGL + OpenGL ES 3 without a window, overlay buffers as render targets
src/caps.rs    E3
src/sys.rs     CPU per thread, memory, temperatures
ui/            the page
scripts/       build.sh (in the container), docker-build.sh, bench.mjs, rtsp.mjs
```

## Not done yet

- Skia. The GPU modes use OpenGL ES directly, which is what Skia sits on; Axis' unchanged
  `axoverlay2-skia` example (Phase 0's "known-good starting point") has not been built or run.
- E4 to E10 (card reads, decoders, delay, uploads, browser conversion, soak, motion mask).
- The stream measurement counts delivered frames and bytes. It does not decode the video, so it does
  not prove that every delivered frame carries a new overlay picture; the frame counter in a
  recording does.
- Only one camera (ARTPEC-8, AXIS OS 12.11) has been measured.

## First results

AXIS P3265-V (ARTPEC-8, Vivante GC8000ULVX, 4 x Cortex-A53), AXIS OS 12.11.147, 1920 x 1080 overlay at
25 updates a second, 60 s per mode, one 1080p25 H.264 stream pulled by the host script. Dec 4, 2026.
The rows are in `results/results.csv`.

| Mode | Shown | Dropped | Work per frame, avg / max | Upload | App CPU (one core) | Stream |
| --- | --- | --- | --- | --- | --- | --- |
| idle | | | | | 0.3 % | 25 fps, 18 kbit/s |
| e1-gpu | 1501 | 0 | 15.8 / 40.6 ms | | 4.6 % | 25 fps, 335 kbit/s |
| e1-cpu | 1501 | 0 | 4.9 / 8.7 ms | | 6.5 % | 25 fps, 303 kbit/s |
| e2-rgba | 1493 | 8 | 27.6 / 311 ms | 9.8 ms | 28 % | 23.5 fps, one second with 1 frame, 2041 kbit/s |
| e2-yuv | 1499 | 2 | 23.9 / 130 ms | 4.0 ms | 15.3 % | 24.9 fps, lowest second 22, 3928 kbit/s |

The E2 rows above were measured with version 0.1.0: no warm-up, and source pictures that jump a
quarter of the width from frame to frame (2 to 4 Mbit/s for the encoder). Version 0.1.1 draws 12
frames before a run counts and uploads a still picture with a small moving bar. The same two modes again:

| Mode | Shown | Dropped | Over the frame time | Work per frame, avg / max | Upload | App CPU (one core) | Stream |
| --- | --- | --- | --- | --- | --- | --- | --- |
| e2-rgba | 1501 | 0 | 6 | 27.3 / 65.6 ms | 9.5 ms | 27 % | 24.6 fps, lowest second 12, longest gap 460 ms, 200 kbit/s |
| e2-yuv | 1501 | 0 | 0 | 23.9 / 31.0 ms | 3.8 ms | 13.2 % | 25.0 fps, lowest second 24, 219 kbit/s |

- Luma and chroma planes with the conversion in a shader pass E2 (upload under 5 ms, nothing dropped,
  stream unchanged). A full RGBA upload per frame does not: 9.5 ms, and the camera's own stream loses
  frames with calm content too.
- Drawing with the GPU costs about 14 to 19 ms of every frame at full HD whatever is drawn (the wait
  for the GPU to finish): fine at 25 updates a second, too much for 50.

## E1 for 10 minutes, and E5 (decoders)

- `e1-gpu` for 600 s: 15001 frames, 0 dropped, 0 over the frame time (work 15.9 ms avg, 24.2 ms max),
  app 4.1 % of a core, stream 25 fps. E1 passes as the plan words it.
- Version 0.2.0 adds `e5-video`: FFmpeg's decoder (statically linked, LGPL parts, NEON) on threads of
  its own, four decoded pictures in a queue, three planes uploaded per frame, conversion in a shader.
  `node scripts/upload.mjs <file>` sends a clip in 4 MB pieces through the camera's web server
  (about 6 MB/s) into `localdata/media`; `node scripts/bench.mjs e5-video --file=<name> --threads=2`.

Clips: 1920 x 1080, 25 fps, 20 s, FFmpeg's `testsrc2` with noise added (hard content), looped. 40 s per run.

| Clip | Decoder threads | Dropped | Over the frame time | App CPU (one core = 100 %) | Device CPU (4 cores) | Stream |
| --- | --- | --- | --- | --- | --- | --- |
| MPEG-2, 8 Mbit/s | 1 | 0 of 1001 | 11 | 95 % | 52 % | 25 fps |
| MPEG-2, 8 Mbit/s | 2 | 0 of 1001 | 18 | 104 % | 54 % | 25 fps |
| H.264 baseline, no deblocking, 1 reference, 4 slices, 4 Mbit/s | 2 | 0 of 1001 | 16 | 107 % | 54 % | 25 fps |
| H.264 high, 4 Mbit/s | 2 | 150 of 1001 | 107 | 193 % | 77 % | 25 fps |

- MPEG-2 and constrained H.264 baseline both play full HD at 25 fps without a dropped frame at about
  one core for the whole app (decoder and drawing), which is about a quarter of the camera's four cores.
  Ordinary H.264 (high profile) does not.
- With a decoder running, drawing takes about 26 ms instead of 18 ms, and a few frames per run go over
  40 ms without being dropped.
- The decode time per picture is only meaningful with one thread (MPEG-2: 34 ms); with two threads the
  decoder works on pictures in parallel.
- Not measured yet: calmer content, quality against the source, MB/s of file, play once instead of loop.
