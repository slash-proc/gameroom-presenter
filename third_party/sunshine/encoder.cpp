// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from LizardByte/Sunshine src/video.cpp; see README.md.
#include "local_capture.h"
#include <algorithm>
#include <climits>
#include <cstdio>
#include <stdexcept>
#include <thread>
extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/opt.h>
#include <libswscale/swscale.h>
}

namespace local_capture {
namespace {
void check(int result, const char *what) {
  if (result >= 0) return;
  char text[AV_ERROR_MAX_STRING_SIZE];
  av_strerror(result, text, sizeof(text));
  throw std::runtime_error(std::string(what) + ": " + text);
}
class VideoEncoder final : public Encoder {
  AVCodecContext *ctx = nullptr;
  AVFrame *frame = nullptr, *hardware_frame = nullptr;
  AVPacket *packet = nullptr;
  AVBufferRef *device = nullptr;
  SwsContext *scaler = nullptr;
  PacketSink output;
  std::string selected_codec, selected_name;
  AVPixelFormat input_format = AV_PIX_FMT_NV12;
public:
  explicit VideoEncoder(PacketSink sink) : output(std::move(sink)) {}
  ~VideoEncoder() override {
    sws_freeContext(scaler);
    av_frame_free(&frame);
    av_frame_free(&hardware_frame);
    av_packet_free(&packet);
    avcodec_free_context(&ctx);
    av_buffer_unref(&device);
  }
  void init(const Settings &settings, const std::string &codec, const std::string &name, const char *render_node) {
    const AVCodec *implementation = avcodec_find_encoder_by_name(name.c_str());
    if (!implementation) throw std::runtime_error("Encoder is not built in");
    selected_codec = codec;
    selected_name = name;
    ctx = avcodec_alloc_context3(implementation);
    if (!ctx) throw std::bad_alloc();
    ctx->width = settings.width;
    ctx->height = settings.height;
    ctx->time_base = AVRational{1, 1000000};
    ctx->framerate = AVRational{settings.fps, 1};
    ctx->bit_rate = int64_t(settings.bitrate) * 1000;
    ctx->rc_max_rate = ctx->bit_rate;
    ctx->rc_buffer_size = int(std::min<int64_t>(INT_MAX, ctx->bit_rate / settings.fps * 2));
    ctx->gop_size = 600;
    ctx->max_b_frames = 0;
    ctx->flags |= AV_CODEC_FLAG_LOW_DELAY | AV_CODEC_FLAG_CLOSED_GOP;
    ctx->color_range = AVCOL_RANGE_MPEG;
    ctx->colorspace = AVCOL_SPC_BT709;
    ctx->color_primaries = AVCOL_PRI_BT709;
    ctx->color_trc = AVCOL_TRC_BT709;
    ctx->thread_count = int(std::min(8u, std::max(1u, std::thread::hardware_concurrency())));
    AVDictionary *options = nullptr;
    if (name == "libx264") {
      input_format = AV_PIX_FMT_YUV420P;
      av_dict_set(&options, "preset", "ultrafast", 0);
      av_dict_set(&options, "tune", "zerolatency", 0);
      av_dict_set(&options, "x264-params", "repeat-headers=1:scenecut=0", 0);
    } else if (name.find("nvenc") != std::string::npos) {
      av_dict_set(&options, "preset", "p1", 0);
      av_dict_set(&options, "tune", "ull", 0);
      av_dict_set(&options, "rc", "cbr", 0);
      av_dict_set(&options, "zerolatency", "1", 0);
      av_dict_set(&options, "forced-idr", "1", 0);
    } else if (name.find("_mf") != std::string::npos) {
      av_dict_set(&options, "hw_encoding", "1", 0);
      av_dict_set(&options, "rate_control", "cbr", 0);
    }
    bool vaapi = name.find("vaapi") != std::string::npos;
    ctx->pix_fmt = vaapi ? AV_PIX_FMT_VAAPI : input_format;
    if (vaapi) {
      check(av_hwdevice_ctx_create(&device, AV_HWDEVICE_TYPE_VAAPI, render_node, nullptr, 0), "Open VA-API device");
      ctx->hw_frames_ctx = av_hwframe_ctx_alloc(device);
      if (!ctx->hw_frames_ctx) throw std::bad_alloc();
      auto *frames = reinterpret_cast<AVHWFramesContext *>(ctx->hw_frames_ctx->data);
      frames->format = AV_PIX_FMT_VAAPI;
      frames->sw_format = input_format;
      frames->width = ctx->width;
      frames->height = ctx->height;
      frames->initial_pool_size = 4;
      check(av_hwframe_ctx_init(ctx->hw_frames_ctx), "Initialize VA-API frames");
      av_dict_set(&options, "async_depth", "1", 0);
    }
    int status = avcodec_open2(ctx, implementation, &options);
    av_dict_free(&options);
    check(status, "Initialize encoder");
    frame = av_frame_alloc();
    packet = av_packet_alloc();
    if (!frame || !packet) throw std::bad_alloc();
    frame->format = input_format;
    frame->width = ctx->width;
    frame->height = ctx->height;
    frame->color_range = ctx->color_range;
    frame->colorspace = ctx->colorspace;
    frame->color_primaries = ctx->color_primaries;
    frame->color_trc = ctx->color_trc;
    check(av_frame_get_buffer(frame, 32), "Allocate encoder input");
    if (vaapi) {
      hardware_frame = av_frame_alloc();
      if (!hardware_frame) throw std::bad_alloc();
    }
  }
  void encode(const Image &image, int64_t pts, bool idr) override {
    check(av_frame_make_writable(frame), "Make frame writable");
    scaler = sws_getCachedContext(scaler, image.width, image.height, AV_PIX_FMT_BGRA,
      ctx->width, ctx->height, input_format, SWS_FAST_BILINEAR, nullptr, nullptr, nullptr);
    if (!scaler) throw std::runtime_error("Cannot create screen scaler");
    const int *coefficients = sws_getCoefficients(SWS_CS_ITU709);
    check(sws_setColorspaceDetails(scaler, coefficients, 1, coefficients, 0, 0, 1 << 16, 1 << 16), "Set SDR colorspace");
    const uint8_t *planes[] = {image.pixels.data()};
    int strides[] = {image.stride};
    check(sws_scale(scaler, planes, strides, 0, image.height, frame->data, frame->linesize), "Scale screen frame");
    frame->pts = pts;
    frame->pict_type = idr ? AV_PICTURE_TYPE_I : AV_PICTURE_TYPE_NONE;
    AVFrame *input = frame;
    if (hardware_frame) {
      av_frame_unref(hardware_frame);
      check(av_hwframe_get_buffer(ctx->hw_frames_ctx, hardware_frame, 0), "Allocate hardware frame");
      check(av_hwframe_transfer_data(hardware_frame, frame, 0), "Upload screen frame");
      check(av_frame_copy_props(hardware_frame, frame), "Copy frame properties");
      input = hardware_frame;
    }
    check(avcodec_send_frame(ctx, input), "Encode screen frame");
    for (;;) {
      int status = avcodec_receive_packet(ctx, packet);
      if (status == AVERROR(EAGAIN) || status == AVERROR_EOF) break;
      check(status, "Receive encoded frame");
      output(packet->data, packet->size, (packet->flags & AV_PKT_FLAG_KEY) != 0, packet->pts);
      av_packet_unref(packet);
    }
  }
  std::string codec() const override { return selected_codec; }
  std::string name() const override { return selected_name; }
};
} // namespace

std::unique_ptr<Encoder> open_encoder(const Settings &settings, PacketSink output, bool software_only) {
  const auto &codec = settings.codec;
  std::vector<std::pair<std::string, std::string>> candidates;
  if (!software_only) {
    candidates.emplace_back(codec + "_nvenc", "");
#ifdef __linux__
    // Try every render node: the first GPU need not own an encoder.
    for (int index = 128; index < 144; ++index) {
      std::string node = "/dev/dri/renderD" + std::to_string(index);
      if (FILE *file = fopen(node.c_str(), "rb")) {
        fclose(file);
        candidates.emplace_back(codec + "_vaapi", node);
      }
    }
#else
    if (codec != "av1") candidates.emplace_back(codec + "_mf", "");
#endif
  }
  if (codec == "h264") candidates.emplace_back("libx264", "");
  for (const auto &[name, node] : candidates) {
    auto encoder = std::make_unique<VideoEncoder>(output);
    try {
      encoder->init(settings, codec, name, node.empty() ? nullptr : node.c_str());
      return encoder;
    } catch (const std::exception &error) {
      fprintf(stderr, "Local capture: %s: %s\n", name.c_str(), error.what());
    }
  }
  throw std::runtime_error("Cannot encode requested " + settings.codec + " at " + std::to_string(settings.width) + "x" + std::to_string(settings.height) +
    ", " + std::to_string(settings.fps) + " fps, " + std::to_string(settings.bitrate) + " kbps. Choose another codec or see Diagnostics for encoder errors.");
}
} // namespace local_capture
