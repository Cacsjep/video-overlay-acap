# Video Overlay for Axis cameras

An ACAP that plays video clips inside the camera's own video stream. Upload a clip, choose where
in the picture it plays, and start it from the page, from a script, or from an event rule of the
camera. Every viewer and every recording of the camera gets the clip in the picture: no extra
stream, no server, no change at the video management system.

Made for digital signage in a camera picture and for short clips on an event, for example
"please drive forward" at a gate when a licence plate was read.

Website: https://cacsjep.github.io/video-overlay-acap/

![The page of the app](docs/screenshot.png)

## What it does

- **Clips** are uploaded in the page or over HTTP, as any common video file (MP4, MOV, MKV, WebM,
  AVI, TS with H.264, H.265, MPEG-4, VP8, VP9 or MPEG-2, up to 4K). The camera converts each upload
  itself to the format it plays with the least CPU.
- **Storage** on the SD card when the camera has one, or in the camera's own memory (200 MB for
  clips). The page shows the room of both; the upload dialog asks where a clip goes and does
  not offer a storage the file does not fit in.
- **Playback** once (the camera's own picture is back at the end) or looped, with an opacity.
- **Placement** by dragging an outline over the live picture: move it, size it by a corner (it
  keeps the shape of the clip), or press Full frame. The place is kept as fractions of the picture,
  so the clip covers the same part of the picture in every stream, whatever its resolution.
- **One request plays a clip**: `POST /local/videooverlay/api/play?file=...`, from a script, another
  system or an event rule of the camera. The page shows the request for what you have set up.
- **Decoding on the camera's CPU**, drawing on its GPU. A full HD clip takes 10 to 15 % of the
  CPU of an ARTPEC-8 camera, a 960 x 540 window about 6 %.

## Status

Version 0.7. Everything below was measured on one camera: an AXIS P3265-V (ARTPEC-8, AXIS OS
12.11). Other chips and AXIS OS versions are untested. Read [Limits](#limits) before relying on it.

## Install

1. Get `signed_Video_Overlay_<version>_aarch64.eap` (or `Video_Overlay_<version>_aarch64.eap`) from the releases of this repository, or build it
   (see [Build](#build)).
2. On the camera, under Apps, add the app and start it. A release has a signed package
   (`signed_Video_Overlay_...`) when one was made for it; the unsigned one, and every package you
   build yourself, needs the switch "Allow unsigned apps" first.
3. Open the app's page: `https://<camera>/local/videooverlay/ui/`

The camera needs AXIS OS 12.11 or later and a 64-bit ARM chip (ARTPEC-8 or ARTPEC-9).

## Clips

Upload any video. The camera decodes with its CPU, so the format of a clip decides how much of the
camera it takes: ordinary H.264 at full HD does not even keep up. So after every upload, from the
page or over the API, the camera converts the file in the background to MPEG-2 without B-frames in
a transport stream, 25 pictures a second, at most 1920 x 1080 (larger videos are scaled down,
videos from a phone held upright are turned). A file that already is like that is left as it is.

- The clip keeps its name, so scripts and event rules that name it go on working.
- The list (`api/media`, and the page) shows `waiting`, `converting` with the progress, `ready`,
  or `failed` with the reason. A clip plays once it is ready.
- Converting takes up to 60 % of the camera's CPU while nothing plays. On an ARTPEC-8 camera a
  1280 x 720 H.264 video then takes about 1.3 times its length, a 1920 x 1080 one about 3.4 times.
  While a clip plays, the converter works in short steps with long pauses and is much slower.
- No sound is kept.

To convert on a PC instead (it is much faster), `scripts/convert.sh` makes the same kind of file
with the ffmpeg of the build container:

```
bash scripts/convert.sh <video> [result.ts] [width, default 1920] [kbit/s, default 6000]
```

### Where clips are kept

On the SD card when one is in the camera and can be written, in the app's own folder there.
Without a card, or when you choose it, in the camera's own memory, where all clips together may
take 200 MB. `api/storage` and the page show the room of both. An upload says where it goes with
`store=sd` or `store=flash` and how large the file is with `size=`; a file that does not fit is
refused with status 507 before a byte of it is kept.

## Start a clip from an event

Set up the clip in the page (which clip, where, how) and copy the address from "API commands"
there. In the camera's own page, under System, Events:

1. Add a recipient of the type HTTP (or HTTPS) with that address, for example
   `http://127.0.0.1/local/videooverlay/api/play?file=drive-forward.mp4&x=0.6&y=0.6&width=0.35&height=0.35`
   and the login of an administrator of the camera.
2. Add a rule with your condition (an input, an analytics event, a schedule) and the action
   "Send notification through HTTP", method POST, to that recipient.

Any other system can do the same from outside with the camera's address.

## HTTP API

Under `https://<camera>/local/videooverlay/`, with the login of an administrator of the camera
(digest or basic, as the camera is set up). Answers are JSON; an error is `{"error": "..."}` with
a matching HTTP status. Requests that change something are POST, PUT or DELETE.

| Request | What it does |
| --- | --- |
| `GET api/info` | The app, its version, the camera's resolution, the limits, and what the last conversion took |
| `GET api/storage` | The SD card and the camera's own memory: available or why not, bytes free, used by clips, in all |
| `GET api/media` | The clips: name, size, storage, `state` of the conversion, what the video holds, `problem` or `advice` if any; and the storages |
| `PUT api/media/<name>?offset=<n>` | One piece of a file, 4 MB at most. Offset 0 starts the file, every further piece continues where it ends. With offset 0 also `store=sd` or `flash` (default: the SD card if it can be used) and `size=<bytes of the whole file>` |
| `DELETE api/media/<name>` | Deletes a clip (and stops it if it plays) |
| `POST api/play?file=<name>` | Plays a clip. Optional: `loop=1`, `opacity`, and the place `x`, `y`, `width`, `height` |
| `POST api/stop` | Ends playback |
| `GET api/status` | What plays: phase, pictures shown and not shown, load, the streams it is drawn into |
| `GET api/events` | The status twice a second, as Server-Sent Events |
| `GET api/streams` | The camera's resolution and its open streams, as the app sees them |

`x`, `y`, `width`, `height` and `opacity` are numbers from 0 to 1. The place is in fractions of
the picture from its top left corner; without it the clip fills the picture. Names of clips are letters, digits, `.`, `_` and `-`.

A phase is `starting`, `playing`, `ended`, `stopped` or `error` (with the reason in `error`).
One clip plays at a time: a new one replaces the one that plays.

Example:

```
curl --anyauth -u root:<password> -k -X PUT --data-binary @clip.ts \
  "https://<camera>/local/videooverlay/api/media/clip.ts?offset=0"
curl --anyauth -u root:<password> -k -X POST \
  "https://<camera>/local/videooverlay/api/play?file=clip.mp4&x=0.6&y=0.6&width=0.35&height=0.35"
```

## How it works

- FFmpeg (linked statically, LGPL parts only) converts uploads to MPEG-2 on a background thread
  and decodes the clip that plays on one thread into a queue of four pictures.
- The render thread hands the three planes of a picture to the GPU straight from the decoder's
  memory, a shader converts them to RGB (BT.709), and the GPU draws into the overlay buffer of
  the camera (Axoverlay 2, as a dma-buf). No copy of a picture is made on the CPU.
- An overlay is made of pixels of one stream. The app asks the camera's video system which streams
  are open and gives each one an overlay of its own, sized for that stream.
- Rust, with a small C layer over FFmpeg. The camera's libraries are opened at run time, none is
  linked, so one binary starts on every camera and says what is missing.
- The page is plain JavaScript (built with Vite) and is inside the binary.

## Measured

AXIS P3265-V, clips of 10 s played once with a viewer on the 1080p stream. Share of the camera's
whole CPU (four cores); no picture was lost in any run and the camera's stream kept 25 a second.

| Clip | App's share of the CPU |
| --- | --- |
| Big Buck Bunny, 1920 x 1080, MPEG-2 without B-frames, 6 Mbit/s | 10 to 12 % |
| Test pattern with noise, 1920 x 1080, MPEG-2 without B-frames, 8 Mbit/s | 15 % |
| The same with B-frames | 21 % |
| 1280 x 720, MPEG-2 without B-frames | 8 % |
| 960 x 540 as a window | 6 to 7 % |
| 960 x 540 window drawn into seven streams at once (320 x 180 to 1920 x 1080) | 8 % |
| H.264 high profile, 1920 x 1080, 4 Mbit/s | 48 %, and 15 % of the pictures lost |

How the format and the drawing path were chosen is in [docs/poc-results.md](docs/poc-results.md).

## Limits

- Tested on one camera model (ARTPEC-8, AXIS OS 12.11). Nothing is known about ARTPEC-9, ARTPEC-7
  or AXIS OS 13.
- No sound. No transparency inside a clip (only one opacity for the whole clip). One clip at a time.
- Every open stream gets an overlay of its own, so each one adds GPU work. A full HD clip on many
  streams at once was not measured.
- In a stream of another shape than the camera's (4:3 from a 16:9 camera) the clip covers the same
  fractions of the picture, so its shape follows the stream's.
- A clip that is played once moves on in time while nobody watches; a looped clip waits.
- Converting on the camera is slow (see Clips), and AV1 is not decoded.
- A clip on the SD card stops with an error when the card is taken out while it plays.
- Nothing plays by itself after a restart of the camera: a rule or a script has to start it.
- A package you build yourself is not signed.

## Build

Needs Docker and Node.js. On Windows:

```
.\build.ps1                 # both apps into build\*.eap
.\deploy.ps1                # installs the player on the camera of camera.env
```

Elsewhere the same steps by hand:

```
(cd ui && npm ci && npm run build); (cd player-ui && npm ci && npm run build)
docker build -t overlaybench-build .
bash scripts/docker-build.sh
```

`camera.env` (never committed) names the camera for the scripts:

```
ip: 192.168.0.90
username: root
password: ...
```

Layout: `src/` is the shared library (overlay, GPU, decoder, HTTP), `src/bin/videooverlay` the
player and `player-ui/` its page, `player-app/` its manifest. `src/bin/overlaybench`, `ui/` and
`app/` are the benchmark app of the proof of concept. `website/` is the site on GitHub Pages (Astro:
`npm ci && npm run build` there).

## Test

```
bash scripts/testclips.sh            # makes the test files in clips/t
node scripts/e2e.mjs                 # every address of the API, from outside, about a minute
node scripts/play.mjs <clip> [--loop] [--x= --y= --width= --height=] [--snapshot=file.jpg]
```

`e2e.mjs` uploads, converts, plays and stops through the camera's web server while it pulls
the camera's stream, and checks the answers, also to bad requests. It leaves nothing on the camera.

## Licence

MIT, see [LICENSE](LICENSE). The built apps contain FFmpeg under the LGPL: see
[THIRD-PARTY.md](THIRD-PARTY.md).
