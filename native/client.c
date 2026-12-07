#define _POSIX_C_SOURCE 200809L
#include <Limelight.h>
#include <errno.h>
#include <signal.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
#include <io.h>
#include <fcntl.h>
static SRWLOCK output_lock = SRWLOCK_INIT;
#define lock_output() AcquireSRWLockExclusive(&output_lock)
#define unlock_output() ReleaseSRWLockExclusive(&output_lock)
#else
#include <pthread.h>
#include <unistd.h>
static pthread_mutex_t output_lock = PTHREAD_MUTEX_INITIALIZER;
#define lock_output() pthread_mutex_lock(&output_lock)
#define unlock_output() pthread_mutex_unlock(&output_lock)
#endif

static volatile sig_atomic_t stopped;
static volatile sig_atomic_t request_idr;
static uint32_t sequence;
static uint64_t epoch, audio_time;
static unsigned frame_duration, audio_duration = 10000;
static unsigned video_codec = 1;

static uint64_t now_us(void) {
#ifdef _WIN32
    LARGE_INTEGER ticks, frequency;
    QueryPerformanceCounter(&ticks); QueryPerformanceFrequency(&frequency);
    return (uint64_t)(ticks.QuadPart / frequency.QuadPart) * 1000000 +
        (uint64_t)(ticks.QuadPart % frequency.QuadPart) * 1000000 / (uint64_t)frequency.QuadPart;
#else
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000 + (uint64_t)t.tv_nsec / 1000;
#endif
}
static void le32(unsigned char *p, uint32_t v) {
    for (int i = 0; i < 4; ++i) p[i] = (unsigned char)(v >> (8 * i));
}
static void header(unsigned char *h, unsigned type, unsigned flags, uint32_t size,
                   uint64_t pts, uint32_t duration) {
    memset(h, 0, 32);
    memcpy(h, "GSW1", 4);
    h[4] = 1; h[5] = (unsigned char)type; h[6] = (unsigned char)flags;
    h[7] = type == 1 ? (unsigned char)video_codec : 0;
    le32(h + 8, sequence++); le32(h + 12, size);
    le32(h + 16, (uint32_t)pts); le32(h + 20, (uint32_t)(pts >> 32));
    le32(h + 24, duration);
}
static void write_all(const void *p, size_t length) {
    const unsigned char *b = p;
    while (length) {
#ifdef _WIN32
        int n = _write(_fileno(stdout), b, (unsigned int)length);
#else
        ssize_t n = write(STDOUT_FILENO, b, length);
#endif
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) { stopped = 1; return; }
        b += n; length -= (size_t)n;
    }
}
static int video_setup(int format, int width, int height, int fps, void *ctx, int flags) {
    (void)ctx; (void)flags;
    const char *name;
    if (format == VIDEO_FORMAT_H264) { video_codec = 1; name = "H.264"; }
    else if (format == VIDEO_FORMAT_H265) { video_codec = 2; name = "HEVC"; }
    else if (format == VIDEO_FORMAT_AV1_MAIN8) { video_codec = 3; name = "AV1"; }
    else return -1;
    fprintf(stderr, "%s %dx%d @ %d fps\n", name, width, height, fps);
    frame_duration = (unsigned)(1000000 / fps);
    return 0;
}
static int video(PDECODE_UNIT du) {
    unsigned char h[32];
    lock_output();
    // Both tracks use the same local monotonic epoch; no video re-encoding.
    uint64_t stamp = now_us() - epoch;
    header(h, 1, du->frameType == FRAME_TYPE_IDR, (uint32_t)du->fullLength, stamp, frame_duration);
    write_all(h, sizeof(h));
    for (PLENTRY p = du->bufferList; p != NULL; p = p->next) write_all(p->data, (size_t)p->length);
    unlock_output();
    return DR_OK;
}
static int audio_init(int configuration, const POPUS_MULTISTREAM_CONFIGURATION config, void *ctx, int flags) {
    (void)configuration; (void)ctx; (void)flags;
    if (config->channelCount != 2 || config->streams != 1 || config->coupledStreams != 1 || config->sampleRate != 48000) {
        fprintf(stderr, "Only 48kHz stereo Opus is supported\n");
        return -1;
    }
    audio_duration = (unsigned)((uint64_t)config->samplesPerFrame * 1000000 / config->sampleRate);
    return 0;
}
static void audio(char *data, int length) {
    if (length <= 0) return; // lost Opus packet: don't send an empty media record
    unsigned char h[32];
    lock_output();
    if (!audio_time) audio_time = now_us() - epoch;
    header(h, 2, 0, (uint32_t)length, audio_time, audio_duration);
    audio_time += audio_duration;
    write_all(h, sizeof(h)); write_all(data, (size_t)length);
    unlock_output();
}
static void log_message(const char *format, ...) {
    va_list args;
    va_start(args, format); vfprintf(stderr, format, args); va_end(args);
}
static void terminated(int error) { fprintf(stderr, "GameStream ended (%d)\n", error); stopped = 1; }
static void signal_stop(int value) { (void)value; stopped = 1; }
#ifndef _WIN32
static void signal_keyframe(int value) { (void)value; request_idr = 1; }
#endif
#ifdef _WIN32
static DWORD WINAPI control_input(LPVOID context) {
#else
static void *control_input(void *context) {
#endif
    (void)context;
    char command[64];
    size_t length = 0;
    // A blocking stdio read holds the stdin lock, which can hang process cleanup.
    for (;;) {
        char byte;
#ifdef _WIN32
        int count = _read(_fileno(stdin), &byte, 1);
#else
        ssize_t count = read(STDIN_FILENO, &byte, 1);
#endif
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) break;
        if (byte != '\n') {
            if (length < sizeof(command) - 1) command[length++] = byte;
            continue;
        }
        command[length] = '\0';
        if (strcmp(command, "keyframe") == 0) request_idr = 1;
        else if (strcmp(command, "stop") == 0) break;
        length = 0;
    }
    stopped = 1;
    return 0;
}
static int unhex(const char *s, char out[16]) {
    if (!s || strlen(s) != 32) return -1;
    for (int i = 0; i < 16; ++i) {
        unsigned value;
        if (sscanf(s + i * 2, "%2x", &value) != 1) return -1;
        out[i] = (char)value;
    }
    return 0;
}
int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--launch-params") == 0) {
        puts(LiGetLaunchUrlQueryParameters()); return 0;
    }
    if (argc != 10) {
        fprintf(stderr, "Usage: gamestream-client host appversion rtsp-url width height fps kbps codec-mask h264|hevc|av1\n");
        return 2;
    }
    SERVER_INFORMATION server;
    STREAM_CONFIGURATION config;
    CONNECTION_LISTENER_CALLBACKS listener;
    DECODER_RENDERER_CALLBACKS decoder;
    AUDIO_RENDERER_CALLBACKS renderer;
    LiInitializeServerInformation(&server);
    LiInitializeStreamConfiguration(&config);
    LiInitializeConnectionCallbacks(&listener);
    LiInitializeVideoCallbacks(&decoder);
    LiInitializeAudioCallbacks(&renderer);
    server.address = argv[1]; server.serverInfoAppVersion = argv[2];
    server.rtspSessionUrl = argv[3]; server.serverCodecModeSupport = atoi(argv[8]);
    config.width = atoi(argv[4]); config.height = atoi(argv[5]); config.fps = atoi(argv[6]);
    config.bitrate = atoi(argv[7]); config.packetSize = 1024;
    if (config.width <= 0 || config.height <= 0 || config.fps <= 0 || config.bitrate <= 0) return 2;
    config.streamingRemotely = STREAM_CFG_AUTO;
    config.audioConfiguration = AUDIO_CONFIGURATION_STEREO;
    if (strcmp(argv[9], "h264") == 0) config.supportedVideoFormats = VIDEO_FORMAT_H264;
    else if (strcmp(argv[9], "hevc") == 0) config.supportedVideoFormats = VIDEO_FORMAT_H265;
    else if (strcmp(argv[9], "av1") == 0) config.supportedVideoFormats = VIDEO_FORMAT_AV1_MAIN8;
    else { fprintf(stderr, "Unknown video codec: %s\n", argv[9]); return 2; }
    config.encryptionFlags = ENCFLG_ALL;
    config.colorSpace = COLORSPACE_REC_709;
    if (unhex(getenv("GS_RIKEY"), config.remoteInputAesKey) || unhex(getenv("GS_RIIV"), config.remoteInputAesIv)) return 2;
    listener.logMessage = log_message; listener.connectionTerminated = terminated;
    decoder.setup = video_setup; decoder.submitDecodeUnit = video;
    // Don't advertise RFI: browser decoders recover through IDRs.
    decoder.capabilities = CAPABILITY_DIRECT_SUBMIT;
    renderer.init = audio_init; renderer.decodeAndPlaySample = audio;
    renderer.capabilities = CAPABILITY_DIRECT_SUBMIT;
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
    signal(SIGINT, signal_stop); signal(SIGTERM, signal_stop);
    if (getenv("GS_CONTROL_STDIN")) {
        HANDLE input_thread = CreateThread(NULL, 0, control_input, NULL, 0, NULL);
        if (input_thread) CloseHandle(input_thread);
    }
#else
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    sigemptyset(&action.sa_mask);
    action.sa_flags = SA_RESTART;
    action.sa_handler = signal_stop;
    sigaction(SIGINT, &action, NULL);
    sigaction(SIGTERM, &action, NULL);
    action.sa_handler = SIG_IGN;
    sigaction(SIGPIPE, &action, NULL);
    action.sa_handler = signal_keyframe;
    sigaction(SIGUSR1, &action, NULL);
    if (getenv("GS_CONTROL_STDIN")) {
        pthread_t input_thread;
        if (pthread_create(&input_thread, NULL, control_input, NULL) == 0) pthread_detach(input_thread);
    }
#endif
    epoch = now_us();
    int result = LiStartConnection(&server, &config, &listener, &decoder, &renderer, NULL, 0, NULL, 0);
    if (result != 0) { fprintf(stderr, "GameStream connect failed (%d)\n", result); return 1; }
    // The WSS publisher requests a keyframe when a viewer joins. Repeated IDRs
    // waste the single-frame encoder budget and can visibly change flat colors.
    while (!stopped) {
#ifdef _WIN32
        Sleep(100);
#else
        struct timespec delay = {0, 100000000}; nanosleep(&delay, NULL);
#endif
        if (request_idr) { request_idr = 0; LiRequestIdrFrame(); }
    }
    LiStopConnection();
    return 0;
}
