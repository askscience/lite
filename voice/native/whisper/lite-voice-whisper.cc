// lite-voice-whisper MODEL_DIR [--threads N]
//
// Whisper for lite-voice: CTranslate2 (the engine of faster-whisper) with a
// model of Systran/faster-whisper-*, on the processor, eight bits a weight.
// It loads the model, prints "ready" and answers requests until its input
// ends. A request is a line and its sound:
//
//   LANGUAGE BEAM SAMPLES\n      `it 5 48000`; the language `-`: it is found out
//   SAMPLES * 2 bytes            16 kHz, mono, signed 16 bits, little endian
//
// The answer is a line, `ok BYTES NO_SPEECH LOGPROB LANGUAGE` and the text's
// bytes, or `error WHAT`. One request is one window of Whisper, 30 seconds at
// the most; lite-voice cuts what is longer.

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <string>
#include <unordered_map>
#include <vector>

#include <ctranslate2/models/whisper.h>

using ctranslate2::StorageView;
typedef std::complex<double> cd;

static const int RATE = 16000, N_FFT = 400, HOP = 160, FRAMES = 3000;
static const int WINDOW = HOP * FRAMES;
static const int BINS = N_FFT / 2 + 1;

// ---- the log-mel spectrogram, as openai/whisper and faster-whisper make it ----

// A transform by halves, down to an odd length (400 = 16 * 25).
static void fft(const cd* in, cd* out, int n, int step, const std::vector<cd>& tw) {
    if (n % 2) {
        for (int k = 0; k < n; k++) {
            cd s = 0;
            for (int j = 0; j < n; j++) s += in[j * step] * tw[(size_t)(j * k % n) * (N_FFT / n)];
            out[k] = s;
        }
        return;
    }
    int h = n / 2;
    fft(in, out, h, step * 2, tw);
    fft(in + step, out + h, h, step * 2, tw);
    for (int k = 0; k < h; k++) {
        cd t = tw[(size_t)k * (N_FFT / n)] * out[k + h];
        cd e = out[k];
        out[k] = e + t;
        out[k + h] = e - t;
    }
}

// The filters of librosa (Slaney's scale and areas).
static std::vector<float> mel_filters(int mels) {
    auto to_hz = [](double m) { return m < 15 ? m * 200.0 / 3 : 1000 * std::exp((m - 15) * std::log(6.4) / 27); };
    const double top = 15 + std::log(8000.0 / 1000) * 27 / std::log(6.4);
    std::vector<double> hz(mels + 2);
    for (int i = 0; i < mels + 2; i++) hz[i] = to_hz(top * i / (mels + 1));
    std::vector<float> f((size_t)mels * BINS);
    for (int m = 0; m < mels; m++)
        for (int b = 0; b < BINS; b++) {
            double x = (double)b * RATE / N_FFT;
            double up = (x - hz[m]) / (hz[m + 1] - hz[m]), down = (hz[m + 2] - x) / (hz[m + 2] - hz[m + 1]);
            f[(size_t)m * BINS + b] = (float)(std::max(0.0, std::min(up, down)) * 2 / (hz[m + 2] - hz[m]));
        }
    return f;
}

// `mels` rows of FRAMES columns; silence fills the window.
static std::vector<float> log_mel(const std::vector<int16_t>& pcm, int mels) {
    static std::vector<cd> tw;
    static std::vector<double> hann;
    static std::vector<float> filters;
    if (tw.empty()) {
        for (int i = 0; i < N_FFT; i++) {
            tw.push_back(std::polar(1.0, -2 * M_PI * i / N_FFT));
            hann.push_back(0.5 - 0.5 * std::cos(2 * M_PI * i / N_FFT));
        }
        filters = mel_filters(mels);
    }
    std::vector<float> out((size_t)mels * FRAMES, -10.0f);
    const int n = (int)std::min<size_t>(pcm.size(), WINDOW);
    // Centred windows, the start reflected.
    auto at = [&](int i) { i = std::abs(i); return i < n ? pcm[i] / 32768.0 : 0.0; };
    std::vector<cd> in(N_FFT), spec(N_FFT);
    std::vector<double> power(BINS);
    const int last = std::min(FRAMES, (n + N_FFT / 2) / HOP + 1);
    for (int t = 0; t < last; t++) {
        for (int i = 0; i < N_FFT; i++) in[i] = at(t * HOP - N_FFT / 2 + i) * hann[i];
        fft(in.data(), spec.data(), N_FFT, 1, tw);
        for (int b = 0; b < BINS; b++) power[b] = std::norm(spec[b]);
        for (int m = 0; m < mels; m++) {
            double s = 0;
            for (int b = 0; b < BINS; b++) s += filters[(size_t)m * BINS + b] * power[b];
            out[(size_t)m * FRAMES + t] = (float)std::log10(std::max(s, 1e-10));
        }
    }
    float top = *std::max_element(out.begin(), out.end());
    for (float& v : out) v = (std::max(v, top - 8) + 4) / 4;
    return out;
}

// ---- tokens to text ----

// The byte each letter of a token stands for (GPT-2's table).
static std::unordered_map<uint32_t, char> byte_of() {
    std::unordered_map<uint32_t, char> m;
    uint32_t next = 256;
    for (int b = 0; b < 256; b++) {
        bool plain = (b >= 33 && b <= 126) || (b >= 161 && b <= 172) || (b >= 174);
        m[plain ? (uint32_t)b : next++] = (char)b;
    }
    return m;
}

static std::string text_of(const std::vector<std::string>& tokens) {
    static const std::unordered_map<uint32_t, char> bytes = byte_of();
    std::string out;
    for (const std::string& t : tokens) {
        if (t.size() > 4 && t.compare(0, 2, "<|") == 0 && t.compare(t.size() - 2, 2, "|>") == 0) continue;
        for (size_t i = 0; i < t.size();) {
            unsigned char c = t[i];
            int len = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
            uint32_t p = len == 1 ? c : c & (0xFF >> (len + 1));
            for (int k = 1; k < len && i + k < t.size(); k++) p = p << 6 | (t[i + k] & 0x3F);
            auto b = bytes.find(p);
            if (b != bytes.end()) out += b->second;
            i += len;
        }
    }
    return out;
}

// The end of the tokens says the same thing over and over: a loop the model fell into.
static bool loops(const std::vector<size_t>& ids) {
    for (size_t n = 1; n <= 12; n++) {
        size_t times = n < 3 ? 8 : 4;
        if (ids.size() < n * times) continue;
        size_t same = 0;
        for (size_t i = ids.size(); i-- > ids.size() - n * (times - 1);) same += ids[i] == ids[i - n];
        if (same == n * (times - 1)) return true;
    }
    return false;
}

int main(int argc, char** argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: lite-voice-whisper MODEL_DIR [--threads N]\n");
        return 2;
    }
    size_t threads = 0;
    for (int i = 2; i + 1 < argc; i += 2)
        if (!strcmp(argv[i], "--threads")) threads = (size_t)atoi(argv[i + 1]);
    try {
        ctranslate2::models::ModelLoader loader(argv[1]);
        loader.device = ctranslate2::Device::CPU;
        loader.compute_type = ctranslate2::ComputeType::INT8;
        ctranslate2::ReplicaPoolConfig config;
        config.num_threads_per_replica = threads;
        ctranslate2::models::Whisper whisper(loader, config);
        const int mels = (int)whisper.n_mels();
        printf("ready\n");
        fflush(stdout);

        char line[128], lang[16];
        while (fgets(line, sizeof line, stdin)) {
            size_t beam = 0, n = 0;
            if (sscanf(line, "%15s %zu %zu", lang, &beam, &n) != 3 || n > (size_t)WINDOW || beam < 1 || beam > 10) {
                printf("error a request that is none\n");
                fflush(stdout);
                return 1;
            }
            std::vector<int16_t> pcm(n);
            if (n && fread(pcm.data(), 2, n, stdin) != n) return 1;
            try {
                std::vector<float> mel = log_mel(pcm, mels);
                StorageView features({1, mels, FRAMES}, mel);
                std::string l = std::string("<|") + lang + "|>";
                if (!strcmp(lang, "-")) {
                    // Each language with its chance, the likeliest first.
                    auto found = whisper.detect_language(features)[0].get();
                    l = found.empty() ? "<|en|>" : found[0].first;
                }
                std::vector<std::vector<std::string>> prompt{{"<|startoftranscript|>"}};
                if (whisper.is_multilingual()) prompt[0].insert(prompt[0].end(), {l, "<|transcribe|>"});
                prompt[0].push_back("<|notimestamps|>");
                ctranslate2::models::WhisperOptions o;
                o.beam_size = beam;
                o.return_scores = true;
                o.return_no_speech_prob = true;
                // Nobody says more than about ten tokens a second.
                o.max_length = std::min<size_t>(448, 40 + n * 10 / RATE);
                auto r = whisper.generate(features, prompt, o)[0].get();
                if (loops(r.sequences_ids[0])) {
                    o.no_repeat_ngram_size = 3;
                    r = whisper.generate(features, prompt, o)[0].get();
                }
                std::string text = text_of(r.sequences[0]);
                printf("ok %zu %.3f %.3f %s\n", text.size(), r.no_speech_prob, r.scores[0], l.substr(2, l.size() - 4).c_str());
                fwrite(text.data(), 1, text.size(), stdout);
            } catch (const std::exception& e) {
                std::string what = e.what();
                std::replace(what.begin(), what.end(), '\n', ' ');
                printf("error %s\n", what.c_str());
            }
            fflush(stdout);
        }
    } catch (const std::exception& e) {
        fprintf(stderr, "lite-voice-whisper: %s\n", e.what());
        return 1;
    }
    return 0;
}
