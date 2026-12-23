// One HTML graphic of a Capture project, offscreen, frame by frame
// (LiteAura's crates/capture-render; the Rust side is src/graphic.rs).
#include "shell.h"
#include <QApplication>
#include <QBuffer>
#include <QImage>
#include <QTimer>
#include <QWebEnginePage>
#include <QWebEngineProfile>
#include <QWebEngineSettings>
#include <QWebEngineUrlRequestInterceptor>
#include <QWebEngineView>
#include <cstdio>
#include <cstring>
#include <unistd.h>

namespace {

// Nothing leaves the page: only inline content may load.
class Offline : public QWebEngineUrlRequestInterceptor {
public:
    void interceptRequest(QWebEngineUrlRequestInfo &info) override {
        const QString s = info.requestUrl().scheme();
        if (s != "data" && s != "blob" && s != "about" && s != "capture") info.block(true);
    }
};

struct Args {
    int width, height, fps;
    double duration, at;
    bool png;
};

bool writeAll(const char *p, size_t n) {
    while (n) {
        ssize_t w = ::write(1, p, n);
        if (w <= 0) return false;
        p += w;
        n -= size_t(w);
    }
    return true;
}

class Renderer : public QObject {
public:
    Renderer(const Args &a, QWebEngineView *v) : args(a), view(v) {}

    void start() {
        total = args.at >= 0 ? 1 : qMax(1, int(args.duration * args.fps + 0.5));
        step();
    }

private:
    Args args;
    QWebEngineView *view;
    int frame = 0, total = 1, polls = 0;

    double timeOf(int i) const { return args.at >= 0 ? args.at : double(i) / args.fps; }

    void step() {
        if (frame >= total) { QApplication::exit(0); return; }
        const double t = timeOf(frame);
        polls = 0;
        // Three animation frames after the seek, then a short settle: with two
        // and 8 ms, Qt sometimes grabbed the frame before (a duplicated frame
        // in videos, a stale picture for --png), most with software WebGL.
        QString js = QStringLiteral("()=>{window.__capDone=true}");
        for (int i = 0; i < 3; ++i) js = QStringLiteral("()=>requestAnimationFrame(%1)").arg(js);
        view->page()->runJavaScript(QStringLiteral(
            "window.__capDone=false;try{capture.seek(%1)}catch(e){};(%2)();").arg(t, 0, 'f', 4).arg(js));
        QTimer::singleShot(4, this, [this] { poll(); });
    }

    void poll() {
        view->page()->runJavaScript(QStringLiteral("window.__capDone===true"), [this](const QVariant &v) {
            if (v.toBool() || ++polls > 200) {
                // One more turn of the event loop so the compositor delivers.
                QTimer::singleShot(16, this, [this] { grab(); });
            } else {
                QTimer::singleShot(2, this, [this] { poll(); });
            }
        });
    }

    void grab() {
        QImage img = view->grab().toImage().convertToFormat(QImage::Format_RGBA8888);
        if (img.width() != args.width || img.height() != args.height)
            img = img.scaled(args.width, args.height, Qt::IgnoreAspectRatio, Qt::SmoothTransformation);
        bool ok;
        if (args.png) {
            QByteArray bytes;
            QBuffer buf(&bytes);
            buf.open(QIODevice::WriteOnly);
            img.save(&buf, "PNG");
            ok = writeAll(bytes.constData(), size_t(bytes.size()));
        } else {
            ok = true;
            for (int y = 0; y < img.height() && ok; ++y)
                ok = writeAll(reinterpret_cast<const char *>(img.constScanLine(y)), size_t(img.width()) * 4);
        }
        if (!ok) { QApplication::exit(3); return; }
        ++frame;
        step();
    }
};

} // namespace

extern "C" int lbh_graphic(const char *page_html, int width, int height, int fps, double duration, double at, int png) {
    const Args a{width, height, fps, duration, at, png != 0};
    qputenv("QT_QPA_PLATFORM", "offscreen");
    qputenv("QTWEBENGINE_CHROMIUM_FLAGS",
            // WebGL (three.js scenes) through SwiftShader, Chromium's
            // software GL: no GPU, no display, the same pixels everywhere.
            "--use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader --ignore-gpu-blocklist "
            "--disable-gpu-compositing --force-device-scale-factor=1 --disable-features=Translate --mute-audio");
    qputenv("QT_SCALE_FACTOR", "1");
    const QString html = QString::fromUtf8(page_html);

    static int qargc = 1;
    static char name[] = "lite-browser";
    static char *qargv[] = {name, nullptr};
    QApplication app(qargc, qargv);

    auto *profile = new QWebEngineProfile(&app); // off the record: nothing on disk
    profile->setHttpCacheType(QWebEngineProfile::NoCache);
    profile->setPersistentCookiesPolicy(QWebEngineProfile::NoPersistentCookies);
    auto *interceptor = new Offline;
    profile->setUrlRequestInterceptor(interceptor);
    auto *page = new QWebEnginePage(profile, &app);
    page->setBackgroundColor(Qt::transparent);
    auto *s = page->settings();
    s->setAttribute(QWebEngineSettings::LocalContentCanAccessRemoteUrls, false);
    s->setAttribute(QWebEngineSettings::LocalContentCanAccessFileUrls, false);
    s->setAttribute(QWebEngineSettings::JavascriptCanOpenWindows, false);
    s->setAttribute(QWebEngineSettings::JavascriptCanAccessClipboard, false);
    s->setAttribute(QWebEngineSettings::PluginsEnabled, false);
    s->setAttribute(QWebEngineSettings::PdfViewerEnabled, false);
    s->setAttribute(QWebEngineSettings::ShowScrollBars, false);

    QWebEngineView view;
    view.setPage(page);
    view.setAttribute(Qt::WA_TranslucentBackground);
    view.setStyleSheet("background: transparent");
    view.resize(a.width, a.height);
    view.show();

    Renderer r(a, &view);
    bool started = false;
    QObject::connect(page, &QWebEnginePage::loadFinished, &app, [&](bool) {
        if (started) return;
        started = true;
        // Let fonts and the first layout settle.
        QTimer::singleShot(60, &app, [&] { r.start(); });
    });
    // A page that never finishes loading still renders what it has.
    QTimer::singleShot(8000, &app, [&] { if (!started) { started = true; r.start(); } });
    // Hard cap: a hostile page cannot keep the export waiting forever.
    // Generous per frame: a 3D scene in software GL takes about 0.3 s a frame
    // at 1080p, so a time cap tied to the clip length killed real exports.
    const double frames = a.at >= 0 ? 1.0 : a.duration * a.fps;
    QTimer::singleShot(int(qMin(4.0 * 3600, qMax(60.0, frames * 3.0 + 60)) * 1000), &app, [] {
        fprintf(stderr, "render timed out\n");
        QApplication::exit(4);
    });
    page->setHtml(html, QUrl("capture://graphic/"));
    const int rc = app.exec();
    // Everything is written; tearing Qt WebEngine down only risks a crash
    // in its own shutdown (profile, GPU thread). Leave at once.
    fflush(stdout);
    _exit(rc);
}
