// The converter: makes of any video file this build can decode the kind of file the camera plays
// with the least CPU: MPEG-2 without B-frames in a transport stream, 25 pictures a second, at most
// full HD. The caller says how many threads the decoder and the encoder may each use, and decides
// how fast it may go (see the tick).
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/display.h>
#include <libavutil/pixdesc.h>
#include <libswscale/swscale.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

#define OUT_FPS 25
#define OUT_WIDTH 1920
#define OUT_HEIGHT 1080
// The largest picture that is taken in: 4K. Nothing larger is given memory.
#define IN_PIXELS (4096 * 2304)
// A gap in the source is filled with the last picture, up to this many.
#define REPEAT_LIMIT 250

// Called for every picture with the share of the file that is done (0 to 1). It may wait, which
// holds the converter; a return value other than 0 ends the conversion.
typedef int (*ConvTick)(void *user, double share);

typedef struct {
    int width, height;
    int fps_num, fps_den;
    long long duration_ms;
    char codec[32];
    char pixel_format[32];
    // Degrees the picture is to be turned clockwise for showing (a phone held upright).
    int rotation;
} ConvInfo;

static int fail(char *err, int size, const char *what, int code) {
    char text[128] = "";
    if (code)
        av_strerror(code, text, sizeof text);
    snprintf(err, size, "%s%s%s", what, code ? ": " : "", text);
    return -1;
}

static int rotation_of(const AVStream *stream) {
    const AVPacketSideData *side =
        av_packet_side_data_get(stream->codecpar->coded_side_data, stream->codecpar->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
    if (!side || side->size < 9 * 4)
        return 0;
    double angle = -av_display_rotation_get((const int32_t *)side->data);
    if (isnan(angle))
        return 0;
    int quarter = (int)lround(angle / 90.0) % 4;
    return (quarter < 0 ? quarter + 4 : quarter) * 90;
}

// Opens the file and finds its video. On success the caller closes *format.
static int open_source(const char *path, AVFormatContext **format, const AVCodec **codec, char *err, int size) {
    int code = avformat_open_input(format, path, NULL, NULL);
    if (code == AVERROR_INVALIDDATA)
        return fail(err, size, "Not a video file the camera knows", 0);
    if (code < 0)
        return fail(err, size, "Opening the file", code);
    if ((code = avformat_find_stream_info(*format, NULL)) < 0)
        return fail(err, size, "Reading the file", code);
    int index = av_find_best_stream(*format, AVMEDIA_TYPE_VIDEO, -1, -1, codec, 0);
    if (index < 0 || !*codec)
        return fail(err, size, "The file has no video the camera can decode (it knows H.264, H.265, MPEG-2, MPEG-4, VP8 and VP9)", 0);
    return index;
}

// What a file holds, without decoding it.
int conv_probe(const char *path, ConvInfo *info, char *err, int size) {
    AVFormatContext *format = NULL;
    const AVCodec *codec = NULL;
    int index = open_source(path, &format, &codec, err, size);
    if (index < 0) {
        avformat_close_input(&format);
        return -1;
    }
    AVStream *stream = format->streams[index];
    AVRational rate = av_guess_frame_rate(format, stream, NULL);
    info->width = stream->codecpar->width;
    info->height = stream->codecpar->height;
    info->fps_num = rate.num;
    info->fps_den = rate.den;
    info->duration_ms = format->duration > 0 ? format->duration / (AV_TIME_BASE / 1000) : 0;
    info->rotation = rotation_of(stream);
    snprintf(info->codec, sizeof info->codec, "%s", codec->name);
    const char *name = av_get_pix_fmt_name(stream->codecpar->format);
    snprintf(info->pixel_format, sizeof info->pixel_format, "%s", name ? name : "");
    avformat_close_input(&format);
    return 0;
}

// Turns one plane clockwise by 90, 180 or 270 degrees. w and h are the size of the source.
static void turn(const uint8_t *src, int src_stride, int w, int h, uint8_t *dst, int dst_stride, int rotation) {
    if (rotation == 90) {
        for (int y = 0; y < w; y++)
            for (int x = 0; x < h; x++)
                dst[y * dst_stride + x] = src[(h - 1 - x) * src_stride + y];
    } else if (rotation == 180) {
        for (int y = 0; y < h; y++)
            for (int x = 0; x < w; x++)
                dst[y * dst_stride + x] = src[(h - 1 - y) * src_stride + (w - 1 - x)];
    } else {
        for (int y = 0; y < w; y++)
            for (int x = 0; x < h; x++)
                dst[y * dst_stride + x] = src[x * src_stride + (w - 1 - y)];
    }
}

typedef struct {
    AVFormatContext *in, *out;
    AVCodecContext *dec, *enc;
    AVStream *stream;
    AVPacket *packet, *made;
    AVFrame *frame, *mid, *picture;
    struct SwsContext *sws;
    int sws_w, sws_h, sws_format;
    int rotation;
    int64_t pts;
} Conv;

static AVFrame *new_frame(int width, int height) {
    AVFrame *frame = av_frame_alloc();
    if (!frame)
        return NULL;
    frame->format = AV_PIX_FMT_YUV420P;
    frame->width = width;
    frame->height = height;
    if (av_frame_get_buffer(frame, 0) < 0)
        av_frame_free(&frame);
    return frame;
}

// Sends the picture (or NULL at the end) to the encoder and writes what comes out.
static int encode(Conv *c, AVFrame *picture, char *err, int size) {
    if (picture)
        picture->pts = c->pts++;
    int code = avcodec_send_frame(c->enc, picture);
    if (code < 0)
        return fail(err, size, "Encoding", code);
    for (;;) {
        code = avcodec_receive_packet(c->enc, c->made);
        if (code == AVERROR(EAGAIN) || code == AVERROR_EOF)
            return 0;
        if (code < 0)
            return fail(err, size, "Encoding", code);
        av_packet_rescale_ts(c->made, c->enc->time_base, c->stream->time_base);
        c->made->stream_index = c->stream->index;
        if ((code = av_interleaved_write_frame(c->out, c->made)) < 0)
            return fail(err, size, "Writing the converted file", code);
    }
}

// Brings a decoded picture to the size, kind and direction of the result, into c->picture.
static int prepare(Conv *c, char *err, int size) {
    AVFrame *f = c->frame;
    if (!c->sws || c->sws_w != f->width || c->sws_h != f->height || c->sws_format != f->format) {
        sws_freeContext(c->sws);
        c->sws = sws_getContext(f->width, f->height, f->format, c->mid->width, c->mid->height, AV_PIX_FMT_YUV420P, SWS_BILINEAR, NULL, NULL, NULL);
        if (!c->sws)
            return fail(err, size, "This kind of picture cannot be converted", 0);
        c->sws_w = f->width;
        c->sws_h = f->height;
        c->sws_format = f->format;
    }
    // The encoder may still hold the last picture.
    if (av_frame_make_writable(c->mid) < 0 || av_frame_make_writable(c->picture) < 0)
        return fail(err, size, "Out of memory", 0);
    sws_scale(c->sws, (const uint8_t *const *)f->data, f->linesize, 0, f->height, c->mid->data, c->mid->linesize);
    if (c->rotation) {
        for (int i = 0; i < 3; i++) {
            int shift = i ? 1 : 0;
            turn(c->mid->data[i], c->mid->linesize[i], c->mid->width >> shift, c->mid->height >> shift, c->picture->data[i], c->picture->linesize[i], c->rotation);
        }
    }
    return 0;
}

static void conv_free(Conv *c) {
    sws_freeContext(c->sws);
    if (c->mid != c->picture)
        av_frame_free(&c->mid);
    av_frame_free(&c->picture);
    av_frame_free(&c->frame);
    av_packet_free(&c->packet);
    av_packet_free(&c->made);
    avcodec_free_context(&c->dec);
    avcodec_free_context(&c->enc);
    if (c->out) {
        if (c->out->pb)
            avio_closep(&c->out->pb);
        avformat_free_context(c->out);
    }
    avformat_close_input(&c->in);
}

// Converts `input` into `output`. Returns 0, 1 when the tick ended it, or -1 with the reason in
// err. The caller removes an unfinished output.
int conv_run(const char *input, const char *output, int threads, ConvTick tick, void *user, char *err, int size) {
    Conv c = {0};
    const AVCodec *codec = NULL;
    int result = -1, code;
    int index = open_source(input, &c.in, &codec, err, size);
    if (index < 0)
        goto end;
    AVStream *source = c.in->streams[index];
    if (source->codecpar->width <= 0 || source->codecpar->height <= 0 || (int64_t)source->codecpar->width * source->codecpar->height > IN_PIXELS) {
        snprintf(err, size, "%d x %d is larger than the camera can convert (4K at most)", source->codecpar->width, source->codecpar->height);
        goto end;
    }
    c.dec = avcodec_alloc_context3(codec);
    if (!c.dec || (code = avcodec_parameters_to_context(c.dec, source->codecpar)) < 0) {
        fail(err, size, "Setting up the decoder", 0);
        goto end;
    }
    c.dec->max_pixels = IN_PIXELS;
    c.dec->thread_count = threads;
    c.dec->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
    if ((code = avcodec_open2(c.dec, codec, NULL)) < 0) {
        fail(err, size, "Opening the decoder", code);
        goto end;
    }

    // The result: the shape of the source as it is shown, inside full HD, even numbers.
    c.rotation = rotation_of(source);
    int side = c.rotation == 90 || c.rotation == 270;
    int shown_w = side ? c.dec->height : c.dec->width, shown_h = side ? c.dec->width : c.dec->height;
    double scale = fmin(1.0, fmin((double)OUT_WIDTH / shown_w, (double)OUT_HEIGHT / shown_h));
    int width = (int)lround(shown_w * scale / 2) * 2, height = (int)lround(shown_h * scale / 2) * 2;
    if (width < 16)
        width = 16;
    if (height < 16)
        height = 16;
    int64_t bit_rate = (int64_t)width * height * 29 / 10;
    if (bit_rate < 1500000)
        bit_rate = 1500000;

    const AVCodec *encoder = avcodec_find_encoder(AV_CODEC_ID_MPEG2VIDEO);
    c.enc = encoder ? avcodec_alloc_context3(encoder) : NULL;
    if (!c.enc) {
        fail(err, size, "The MPEG-2 encoder is missing", 0);
        goto end;
    }
    c.enc->width = width;
    c.enc->height = height;
    c.enc->time_base = (AVRational){1, OUT_FPS};
    c.enc->framerate = (AVRational){OUT_FPS, 1};
    c.enc->pix_fmt = AV_PIX_FMT_YUV420P;
    c.enc->bit_rate = bit_rate;
    c.enc->rc_max_rate = bit_rate * 3 / 2;
    c.enc->rc_buffer_size = 4000000;
    c.enc->gop_size = 12;
    c.enc->max_b_frames = 0;
    c.enc->thread_count = threads;
    if ((code = avcodec_open2(c.enc, encoder, NULL)) < 0) {
        fail(err, size, "Opening the encoder", code);
        goto end;
    }
    if ((code = avformat_alloc_output_context2(&c.out, NULL, "mpegts", NULL)) < 0 || !c.out) {
        fail(err, size, "Setting up the converted file", code);
        goto end;
    }
    c.stream = avformat_new_stream(c.out, NULL);
    if (!c.stream || avcodec_parameters_from_context(c.stream->codecpar, c.enc) < 0) {
        fail(err, size, "Out of memory", 0);
        goto end;
    }
    c.stream->time_base = c.enc->time_base;
    c.stream->avg_frame_rate = c.enc->framerate;
    if ((code = avio_open(&c.out->pb, output, AVIO_FLAG_WRITE)) < 0 || (code = avformat_write_header(c.out, NULL)) < 0) {
        fail(err, size, "Writing the converted file", code);
        goto end;
    }

    c.packet = av_packet_alloc();
    c.made = av_packet_alloc();
    c.frame = av_frame_alloc();
    c.picture = new_frame(width, height);
    c.mid = c.rotation ? (side ? new_frame(height, width) : new_frame(width, height)) : c.picture;
    if (!c.packet || !c.made || !c.frame || !c.picture || !c.mid) {
        fail(err, size, "Out of memory", 0);
        goto end;
    }

    double seconds = c.in->duration > 0 ? (double)c.in->duration / AV_TIME_BASE : 0;
    double unit = av_q2d(source->time_base);
    int64_t first = AV_NOPTS_VALUE, next = 0;
    int draining = 0, damaged = 0;
    for (;;) {
        code = avcodec_receive_frame(c.dec, c.frame);
        if (code == 0) {
            // Where the picture belongs in a result of 25 a second. A source with fewer pictures
            // leaves gaps, which the last picture fills; one with more is thinned.
            int64_t stamp = c.frame->best_effort_timestamp, place = next;
            if (stamp != AV_NOPTS_VALUE) {
                if (first == AV_NOPTS_VALUE)
                    first = stamp;
                place = llround((double)(stamp - first) * unit * OUT_FPS);
            }
            if (place >= next || c.pts == 0) {
                int repeats = c.pts == 0 ? 0 : (int)FFMIN(place - next, REPEAT_LIMIT);
                for (int i = 0; i < repeats; i++)
                    if (encode(&c, c.picture, err, size) < 0)
                        goto end;
                if (prepare(&c, err, size) < 0 || encode(&c, c.picture, err, size) < 0)
                    goto end;
                next = place + 1;
            }
            av_frame_unref(c.frame);
            double share = seconds > 0 ? (double)next / OUT_FPS / seconds : 0;
            if (tick && tick(user, share > 1 ? 1 : share)) {
                result = 1;
                goto end;
            }
            continue;
        }
        if (code == AVERROR_EOF)
            break;
        // A damaged piece of the file is passed over; only many end the conversion.
        if (code == AVERROR_INVALIDDATA && damaged++ < 200)
            continue;
        if (code != AVERROR(EAGAIN) || draining) {
            fail(err, size, "Decoding", code);
            goto end;
        }
        code = av_read_frame(c.in, c.packet);
        if (code == AVERROR_EOF) {
            draining = 1;
            avcodec_send_packet(c.dec, NULL);
            continue;
        }
        if (code < 0) {
            fail(err, size, "Reading the file", code);
            goto end;
        }
        if (c.packet->stream_index == index) {
            code = avcodec_send_packet(c.dec, c.packet);
            if (code < 0 && code != AVERROR(EAGAIN) && !(code == AVERROR_INVALIDDATA && damaged++ < 200)) {
                av_packet_unref(c.packet);
                fail(err, size, "Decoding", code);
                goto end;
            }
        }
        av_packet_unref(c.packet);
    }
    if (c.pts == 0) {
        fail(err, size, "The file holds no picture", 0);
        goto end;
    }
    if (encode(&c, NULL, err, size) < 0)
        goto end;
    if ((code = av_write_trailer(c.out)) < 0) {
        fail(err, size, "Ending the converted file", code);
        goto end;
    }
    result = 0;
end:
    conv_free(&c);
    return result;
}
