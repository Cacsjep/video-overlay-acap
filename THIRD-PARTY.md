# Third-party software

The source code of this project is under the MIT licence (see LICENSE). The built apps also
contain the following.

## FFmpeg

The apps link FFmpeg's libavformat, libavcodec, libswscale and libavutil statically (version 7.1.1,
see the Dockerfile), built without GPL and without non-free parts: the video decoders for H.264,
H.265, MPEG-1/2, MPEG-4, VP8 and VP9 with their parsers, the MPEG-2 video encoder, and a few file
formats. These libraries are under the GNU Lesser General Public
License, version 2.1 or later: https://ffmpeg.org/legal.html

FFmpeg is used unchanged. Its source is downloaded from https://ffmpeg.org/releases/ by the
Dockerfile, which also holds the exact configure line. Everything needed to build the apps again
with another version of these libraries is in this repository (Dockerfile, scripts/build.sh,
build.rs): change `FFMPEG_VERSION` or point `FFMPEG_DIR` at your own build, and run the build.

H.264, H.265, MPEG-4 and MPEG-2 may be covered by patents in some countries. Whoever distributes or uses the
apps is responsible for any licence that needs.

## Rust crates

- libloading (ISC), to open the camera's libraries at run time
- flate2 (MIT or Apache-2.0) and cc (MIT or Apache-2.0), at build time

## Page

- media-stream-library (MIT, Axis Communications), for the live picture in the pages
