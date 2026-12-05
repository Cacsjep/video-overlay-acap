// A thin layer over FFmpeg's libavformat and libavcodec: opens a video file, hands out one decoded
// frame after the other as three planes (YUV 4:2:0), and at the end of the file either starts
// again at the beginning or says that it is over. Linked statically; LGPL parts of FFmpeg only.
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/pixdesc.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    AVFormatContext *format;
    AVCodecContext *codec;
    AVPacket *packet;
    AVFrame *frame;
    int stream;
    int loop;
    int draining;
    int pixel_format;
} Dec;

// The largest picture: full HD, as H.264 stores it (1088 rows). Nothing larger is given memory.
#define MAX_WIDTH 1920
#define MAX_HEIGHT 1088
// Damaged pieces of a file that are passed over in a row before the clip ends with an error.
#define DAMAGED_LIMIT 50

typedef struct {
    const uint8_t *plane[3];
    int stride[3];
    int width, height;
    int chroma_width, chroma_height;
    // The picture itself: the planes stay valid until dec_frame_free is called with it.
    void *ref;
} DecFrame;

typedef struct {
    int width, height;
    int fps_num, fps_den;
    long long bit_rate;
    long long duration_ms;
    char codec[32];
    char pixel_format[32];
    char profile[32];
    int b_frames;
} DecInfo;

static void fail(char *err, int size, const char *what, int code) {
    char text[128] = "";
    if (code)
        av_strerror(code, text, sizeof text);
    snprintf(err, size, "%s%s%s", what, code ? ": " : "", text);
}

void dec_close(Dec *d) {
    if (!d)
        return;
    av_frame_free(&d->frame);
    av_packet_free(&d->packet);
    avcodec_free_context(&d->codec);
    avformat_close_input(&d->format);
    av_free(d);
}

Dec *dec_open(const char *path, int threads, int loop, DecInfo *info, char *err, int err_size) {
    Dec *d = av_mallocz(sizeof *d);
    if (!d) {
        fail(err, err_size, "Out of memory", 0);
        return NULL;
    }
    d->loop = loop;
    int code = avformat_open_input(&d->format, path, NULL, NULL);
    if (code == AVERROR_INVALIDDATA) {
        fail(err, err_size, "Not a video file the camera can play: it takes MPEG-2 or H.264 in a .ts, .mpg, .mp4 or .mov file. Convert it first", 0);
        dec_close(d);
        return NULL;
    }
    if (code < 0) {
        fail(err, err_size, "Opening the file", code);
        dec_close(d);
        return NULL;
    }
    if ((code = avformat_find_stream_info(d->format, NULL)) < 0) {
        fail(err, err_size, "Reading the file", code);
        dec_close(d);
        return NULL;
    }
    const AVCodec *codec = NULL;
    d->stream = av_find_best_stream(d->format, AVMEDIA_TYPE_VIDEO, -1, -1, &codec, 0);
    if (d->stream < 0 || !codec) {
        fail(err, err_size, "The file has no video this build can decode (MPEG-2 or H.264)", 0);
        dec_close(d);
        return NULL;
    }
    AVStream *stream = d->format->streams[d->stream];
    // Refused before the decoder is opened: a file can announce a picture of any size, and the
    // decoder would take the memory for it.
    if (stream->codecpar->width > MAX_WIDTH || stream->codecpar->height > MAX_HEIGHT) {
        snprintf(err, err_size, "%d x %d is larger than full HD: convert the clip to 1920 x 1080 or smaller", stream->codecpar->width, stream->codecpar->height);
        dec_close(d);
        return NULL;
    }
    d->codec = avcodec_alloc_context3(codec);
    if (!d->codec || (code = avcodec_parameters_to_context(d->codec, stream->codecpar)) < 0) {
        fail(err, err_size, "Setting up the decoder", d->codec ? code : 0);
        dec_close(d);
        return NULL;
    }
    // Also for a file that changes its size on the way.
    d->codec->max_pixels = MAX_WIDTH * MAX_HEIGHT;
    d->codec->thread_count = threads;
    d->codec->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
    if ((code = avcodec_open2(d->codec, codec, NULL)) < 0) {
        fail(err, err_size, "Opening the decoder", code);
        dec_close(d);
        return NULL;
    }
    if (d->codec->pix_fmt != AV_PIX_FMT_YUV420P && d->codec->pix_fmt != AV_PIX_FMT_YUVJ420P) {
        fail(err, err_size, "Only YUV 4:2:0 with 8 bits is supported", 0);
        dec_close(d);
        return NULL;
    }
    d->pixel_format = d->codec->pix_fmt;
    d->packet = av_packet_alloc();
    d->frame = av_frame_alloc();
    if (!d->packet || !d->frame) {
        fail(err, err_size, "Out of memory", 0);
        dec_close(d);
        return NULL;
    }
    AVRational rate = av_guess_frame_rate(d->format, stream, NULL);
    info->width = d->codec->width;
    info->height = d->codec->height;
    info->fps_num = rate.num;
    info->fps_den = rate.den;
    info->bit_rate = d->format->bit_rate;
    info->duration_ms = d->format->duration > 0 ? d->format->duration / (AV_TIME_BASE / 1000) : 0;
    snprintf(info->codec, sizeof info->codec, "%s", codec->name);
    const char *profile = avcodec_profile_name(codec->id, d->codec->profile);
    snprintf(info->profile, sizeof info->profile, "%s", profile ? profile : "");
    info->b_frames = d->codec->has_b_frames > 0;
    snprintf(info->pixel_format, sizeof info->pixel_format, "%s", av_get_pix_fmt_name(d->codec->pix_fmt));
    return d;
}

// The next frame. It belongs to the caller, who gives it back with dec_frame_free (from any
// thread, also after dec_close): the planes are the decoder's own memory, not a copy.
// Returns 0, 1 when a file that is played once has ended, or a negative error.
int dec_next(Dec *d, DecFrame *out, char *err, int err_size) {
    int rewound = 0, damaged = 0;
    for (;;) {
        int code = avcodec_receive_frame(d->codec, d->frame);
        if (code == 0) {
            if (d->frame->format != d->pixel_format) {
                av_frame_unref(d->frame);
                fail(err, err_size, "The video changes its kind of picture on the way, which is not supported", 0);
                return -1;
            }
            for (int i = 0; i < 3; i++) {
                out->plane[i] = d->frame->data[i];
                out->stride[i] = d->frame->linesize[i];
            }
            out->width = d->frame->width;
            out->height = d->frame->height;
            out->chroma_width = (d->frame->width + 1) / 2;
            out->chroma_height = (d->frame->height + 1) / 2;
            // The planes above are reference-counted buffers: they move with the reference.
            AVFrame *keep = av_frame_alloc();
            if (!keep) {
                av_frame_unref(d->frame);
                fail(err, err_size, "Out of memory", 0);
                return -1;
            }
            av_frame_move_ref(keep, d->frame);
            out->ref = keep;
            return 0;
        }
        if (code == AVERROR_EOF) {
            // The end of the file, and every picture that was still inside the decoder is out.
            if (!d->loop)
                return 1;
            if (rewound++ > 1) {
                fail(err, err_size, "The file holds no picture", 0);
                return -1;
            }
            // Start again at the beginning.
            avcodec_flush_buffers(d->codec);
            d->draining = 0;
            code = av_seek_frame(d->format, -1, 0, AVSEEK_FLAG_BACKWARD);
            if (code < 0)
                code = av_seek_frame(d->format, -1, 0, AVSEEK_FLAG_BYTE);
            if (code < 0) {
                fail(err, err_size, "Going back to the start of the file", code);
                return -1;
            }
            continue;
        }
        // A damaged piece of the file is passed over; only many in a row end the clip.
        if (code == AVERROR_INVALIDDATA && damaged++ < DAMAGED_LIMIT)
            continue;
        if (code != AVERROR(EAGAIN) || d->draining) {
            fail(err, err_size, "Decoding", code);
            return -1;
        }
        code = av_read_frame(d->format, d->packet);
        if (code == AVERROR_EOF) {
            // The pictures still inside the decoder come out before the clip ends or starts again.
            d->draining = 1;
            avcodec_send_packet(d->codec, NULL);
            continue;
        }
        if (code < 0) {
            fail(err, err_size, "Reading the file", code);
            return -1;
        }
        if (d->packet->stream_index == d->stream) {
            code = avcodec_send_packet(d->codec, d->packet);
            if (code < 0 && code != AVERROR(EAGAIN) && !(code == AVERROR_INVALIDDATA && damaged++ < DAMAGED_LIMIT)) {
                av_packet_unref(d->packet);
                fail(err, err_size, "Decoding", code);
                return -1;
            }
        }
        av_packet_unref(d->packet);
    }
}

void dec_frame_free(void *ref) {
    AVFrame *frame = ref;
    av_frame_free(&frame);
}

// FFmpeg 7.1 built without the AV1 decoder can still refer to this function of the AV1 film grain
// code from its H.264 SEI code, without building the file that holds it. Weak: a build of FFmpeg
// that has the real one uses that.
__attribute__((weak)) void ff_aom_uninit_film_grain_params(void *params) {
    (void)params;
}
