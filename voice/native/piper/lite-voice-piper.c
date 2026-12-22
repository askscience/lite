/*
 * lite-voice-piper: runs one Piper voice (a VITS model in ONNX format) for
 * lite-voice, which supervises it. ONNX Runtime is linked in statically, so
 * the binary is the same on every distribution (static musl).
 *
 * lite-voice turns text into Piper's phoneme ids itself (it already links
 * eSpeak NG); this program only runs the model. It starts, loads the model,
 * writes "ready\n" (or "error <message>\n") on standard output, then answers
 * requests on standard input until it closes:
 *
 *   request (little-endian, native on every supported machine):
 *     u32 n            phoneme ids that follow
 *     f32 noise_scale, f32 length_scale, f32 noise_w
 *     i64 speaker      -1 for single-speaker voices
 *     i64 ids[n]
 *   reply:
 *     i32 count        samples that follow (float, -1..1 roughly), or -1
 *     f32 samples[count]   or, after -1: u32 len, len bytes of message
 *
 *   lite-voice-piper MODEL [--threads N] [--no-arena] [--level L] [--no-prepack] [--times]
 *   lite-voice-piper --optimize MODEL.onnx OUT.ort [--threads N] [--level L]
 *
 * MODEL is the voice's .onnx, or the .ort file --optimize made of it: the
 * graph already optimized, in ONNX Runtime's own format, so loading skips
 * the optimizer and reads the weights from the mapped file in place. Made
 * on the machine that runs it (at the "all" level the graph is fitted to
 * this CPU), right after the voice is downloaded.
 *
 * --level: all (the default for .onnx), extended, basic or none (the
 * default for .ort). --times writes how long each step took on stderr,
 * --verbose ONNX Runtime's own log too.
 *
 * Waiting for a request costs nothing: ONNX Runtime's threads do not spin.
 */

#define _POSIX_C_SOURCE 200809L

#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#include "onnxruntime_c_api.h"

static const OrtApi *ort;

static void die(const char *what, OrtStatus *st) {
    printf("error %s: %s\n", what, st ? ort->GetErrorMessage(st) : "failed");
    fflush(stdout);
    exit(1);
}

#define CHECK(what, call)                \
    do {                                 \
        OrtStatus *st_ = (call);         \
        if (st_) die((what), st_);       \
    } while (0)

static int read_all(void *buf, size_t n) {
    return fread(buf, 1, n, stdin) == n;
}

static int times;
static double t_start;

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static void mark(const char *what) {
    if (times) fprintf(stderr, "lite-voice-piper: %-10s %.3f s\n", what, now() - t_start);
}

static int ends_with(const char *s, const char *end) {
    size_t a = strlen(s), b = strlen(end);
    return a >= b && !strcmp(s + a - b, end);
}

static int level_of(const char *name, GraphOptimizationLevel *out) {
    if (!strcmp(name, "all")) *out = ORT_ENABLE_ALL;
    else if (!strcmp(name, "extended")) *out = ORT_ENABLE_EXTENDED;
    else if (!strcmp(name, "basic")) *out = ORT_ENABLE_BASIC;
    else if (!strcmp(name, "none")) *out = ORT_DISABLE_ALL;
    else return 0;
    return 1;
}

static void reply_error(const char *msg) {
    int32_t neg = -1;
    uint32_t len = (uint32_t)strlen(msg);
    fwrite(&neg, 4, 1, stdout);
    fwrite(&len, 4, 1, stdout);
    fwrite(msg, 1, len, stdout);
    fflush(stdout);
}

int main(int argc, char **argv) {
    t_start = now();
    const char *model = NULL, *optimize_to = NULL, *level_name = NULL;
    int threads = 1, arena = 1, prepack = 1, verbose = 0;
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--threads") && i + 1 < argc)
            threads = atoi(argv[++i]);
        else if (!strcmp(argv[i], "--no-arena"))
            arena = 0;
        else if (!strcmp(argv[i], "--no-prepack"))
            prepack = 0;
        else if (!strcmp(argv[i], "--times"))
            times = 1;
        else if (!strcmp(argv[i], "--verbose"))
            verbose = times = 1;
        else if (!strcmp(argv[i], "--level") && i + 1 < argc)
            level_name = argv[++i];
        else if (!strcmp(argv[i], "--optimize") && i + 2 < argc) {
            model = argv[++i];
            optimize_to = argv[++i];
        } else if (!strcmp(argv[i], "--version")) {
            printf("lite-voice-piper 2 (ONNX Runtime %s)\n", OrtGetApiBase()->GetVersionString());
            return 0;
        } else
            model = argv[i];
    }
    if (!model) {
        fprintf(stderr, "usage: lite-voice-piper MODEL [--threads N] [--no-arena] [--level L] [--no-prepack] [--times]\n"
                        "       lite-voice-piper --optimize MODEL.onnx OUT.ort [--threads N] [--level L]\n");
        return 2;
    }
    if (threads < 1) threads = 1;
    int ort_format = !optimize_to && ends_with(model, ".ort");
    GraphOptimizationLevel level = ort_format ? ORT_DISABLE_ALL : ORT_ENABLE_ALL;
    if (level_name && !level_of(level_name, &level)) {
        fprintf(stderr, "lite-voice-piper: unknown level %s\n", level_name);
        return 2;
    }
    ort = OrtGetApiBase()->GetApi(ORT_API_VERSION);
    if (!ort) {
        printf("error ONNX Runtime API %d missing\n", ORT_API_VERSION);
        return 1;
    }

    OrtEnv *env;
    CHECK("environment", ort->CreateEnv(verbose ? ORT_LOGGING_LEVEL_VERBOSE : ORT_LOGGING_LEVEL_ERROR, "lite-voice-piper", &env));
    OrtSessionOptions *so;
    CHECK("options", ort->CreateSessionOptions(&so));
    if (verbose) CHECK("log", ort->SetSessionLogSeverityLevel(so, 0));
    CHECK("threads", ort->SetIntraOpNumThreads(so, threads));
    CHECK("threads", ort->SetInterOpNumThreads(so, 1));
    CHECK("optimization", ort->SetSessionGraphOptimizationLevel(so, level));
    CHECK("spinning", ort->AddSessionConfigEntry(so, "session.intra_op.allow_spinning", "0"));
    CHECK("spinning", ort->AddSessionConfigEntry(so, "session.inter_op.allow_spinning", "0"));
    if (!arena) CHECK("arena", ort->DisableCpuMemArena(so));
    if (!prepack) CHECK("prepacking", ort->AddSessionConfigEntry(so, "session.disable_prepacking", "1"));
    mark("options");

    OrtSession *session;
    if (optimize_to) {
        /* Write the optimized graph in ONNX Runtime's format, then stop. */
        CHECK("output", ort->SetOptimizedModelFilePath(so, optimize_to));
        CHECK("output", ort->AddSessionConfigEntry(so, "session.save_model_format", "ORT"));
        CHECK("model", ort->CreateSession(env, model, so, &session));
        mark("optimized");
        ort->ReleaseSession(session);
        ort->ReleaseSessionOptions(so);
        ort->ReleaseEnv(env);
        printf("ready\n");
        return 0;
    }
    void *bytes = NULL;
    size_t nbytes = 0;
    if (ort_format) {
        /* The file stays mapped while the session lives: the weights are
         * read from it in place, and pages the kernels do not repack stay
         * clean page cache, not memory of this process. */
        int fd = open(model, O_RDONLY | O_CLOEXEC);
        struct stat stt;
        if (fd < 0 || fstat(fd, &stt) < 0) {
            printf("error model: cannot open %s\n", model);
            return 1;
        }
        nbytes = (size_t)stt.st_size;
        bytes = mmap(NULL, nbytes, PROT_READ, MAP_PRIVATE, fd, 0);
        close(fd);
        if (bytes == MAP_FAILED) {
            printf("error model: cannot map %s\n", model);
            return 1;
        }
        CHECK("options", ort->AddSessionConfigEntry(so, "session.use_ort_model_bytes_directly", "1"));
        CHECK("options", ort->AddSessionConfigEntry(so, "session.use_ort_model_bytes_for_initializers", "1"));
        CHECK("model", ort->CreateSessionFromArray(env, bytes, nbytes, so, &session));
    } else {
        CHECK("model", ort->CreateSession(env, model, so, &session));
    }
    mark("session");

    /* Multi-speaker voices have a fourth input, "sid". */
    size_t inputs = 0;
    CHECK("inputs", ort->SessionGetInputCount(session, &inputs));
    int has_sid = inputs >= 4;

    OrtMemoryInfo *mem;
    CHECK("memory", ort->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &mem));

    printf("ready\n");
    fflush(stdout);
    int first = 1;

    const char *in_names[4] = {"input", "input_lengths", "scales", "sid"};
    const char *out_names[1] = {"output"};
    int64_t *ids = NULL;
    size_t cap = 0;
    for (;;) {
        uint32_t n;
        float scales[3];
        int64_t speaker;
        if (!read_all(&n, 4) || !read_all(scales, 12) || !read_all(&speaker, 8)) break;
        if (n == 0 || n > 1u << 20) {
            reply_error("bad request");
            break;
        }
        if (n > cap) {
            int64_t *grown = realloc(ids, n * sizeof *ids);
            if (!grown) {
                reply_error("out of memory");
                break;
            }
            ids = grown;
            cap = n;
        }
        if (!read_all(ids, n * sizeof *ids)) break;

        int64_t len = n, ids_shape[2] = {1, n}, len_shape[1] = {1}, scales_shape[1] = {3}, sid_shape[1] = {1};
        int64_t sid = speaker < 0 ? 0 : speaker;
        OrtValue *in[4] = {NULL, NULL, NULL, NULL}, *out = NULL;
        OrtStatus *st = ort->CreateTensorWithDataAsOrtValue(mem, ids, n * sizeof *ids, ids_shape, 2, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &in[0]);
        if (!st) st = ort->CreateTensorWithDataAsOrtValue(mem, &len, sizeof len, len_shape, 1, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &in[1]);
        if (!st) st = ort->CreateTensorWithDataAsOrtValue(mem, scales, sizeof scales, scales_shape, 1, ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT, &in[2]);
        if (!st && has_sid) st = ort->CreateTensorWithDataAsOrtValue(mem, &sid, sizeof sid, sid_shape, 1, ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64, &in[3]);
        if (!st) st = ort->Run(session, NULL, in_names, (const OrtValue *const *)in, has_sid ? 4 : 3, out_names, 1, &out);
        float *samples = NULL;
        size_t count = 0;
        if (!st) st = ort->GetTensorMutableData(out, (void **)&samples);
        if (!st) {
            OrtTensorTypeAndShapeInfo *info;
            st = ort->GetTensorTypeAndShape(out, &info);
            if (!st) {
                st = ort->GetTensorShapeElementCount(info, &count);
                ort->ReleaseTensorTypeAndShapeInfo(info);
            }
        }
        if (st) {
            reply_error(ort->GetErrorMessage(st));
            ort->ReleaseStatus(st);
        } else {
            int32_t c = (int32_t)count;
            fwrite(&c, 4, 1, stdout);
            fwrite(samples, sizeof(float), count, stdout);
            fflush(stdout);
            if (first) mark("first run");
            first = 0;
        }
        for (int i = 0; i < 4; i++)
            if (in[i]) ort->ReleaseValue(in[i]);
        if (out) ort->ReleaseValue(out);
    }
    free(ids);
    ort->ReleaseMemoryInfo(mem);
    ort->ReleaseSession(session);
    ort->ReleaseSessionOptions(so);
    ort->ReleaseEnv(env);
    if (bytes) munmap(bytes, nbytes);
    return 0;
}
