// lite-browser's Qt shell: the window, the Qt WebEngine pages, the popups.
//
// Rust (src/) keeps every piece of state and draws the chrome, the start page
// and the popups with lite-ui; this file only hosts them. A LiteSurface is a
// QWidget whose pixels come from lb_paint (a QImage over Rust's buffer, only
// the exposed area is copied) and whose input goes back to Rust. The pages are
// QWebEngineViews in the same window, so the page is a real Qt surface under
// the chrome and the popups are real Wayland popups (xdg_popup) above it: no
// picture of the page is ever made.
//
// No Q_OBJECT anywhere: every connection is a lambda, so no moc step.

#include "shell.h"

#include <QApplication>
#include <QClipboard>
#include <QCloseEvent>
#include <QDir>
#include <QHash>
#include <QImage>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonArray>
#include <QKeyEvent>
#include <QMouseEvent>
#include <QNetworkCookie>
#include <QPainter>
#include <QPointer>
#include <QMap>
#include <QQuickWindow>
#include <QRegularExpression>
#include <QSocketNotifier>
#include <QStackedWidget>
#include <QTimer>
#include <QScreen>
#include <QVBoxLayout>
#include <QWheelEvent>
#include <QWindow>
#include <QWebEngineContextMenuRequest>
#include <QWebEngineCookieStore>
#include <QWebEngineDownloadRequest>
#include <QWebEngineFindTextResult>
#include <QWebEngineFullScreenRequest>
#include <QWebEngineHistory>
#include <QWebEngineNewWindowRequest>
#include <QWebEnginePage>
#include <QWebEngineProfile>
#include <QWebEngineScript>
#include <QWebEngineScriptCollection>
#include <QWebEngineSettings>
#include <QWebEngineUrlRequestInterceptor>
#include <QWebEngineView>

#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace {

// evdev button codes, as lite-ui uses them.
constexpr int BTN_LEFT = 0x110, BTN_RIGHT = 0x111, BTN_MIDDLE = 0x112;

int evdev_button(Qt::MouseButton b) {
    switch (b) {
    case Qt::RightButton: return BTN_RIGHT;
    case Qt::MiddleButton: return BTN_MIDDLE;
    default: return BTN_LEFT;
    }
}

// Qt keys as lite-ui's named keys (evdev numbers, see ui/src/keys.rs).
uint32_t key_code(int k) {
    switch (k) {
    case Qt::Key_Escape: return 1;
    case Qt::Key_Backspace: return 14;
    case Qt::Key_Tab: case Qt::Key_Backtab: return 15;
    case Qt::Key_Return: case Qt::Key_Enter: return 28;
    case Qt::Key_Home: return 102;
    case Qt::Key_Up: return 103;
    case Qt::Key_PageUp: return 104;
    case Qt::Key_Left: return 105;
    case Qt::Key_Right: return 106;
    case Qt::Key_End: return 107;
    case Qt::Key_Down: return 108;
    case Qt::Key_PageDown: return 109;
    case Qt::Key_Insert: return 110;
    case Qt::Key_Delete: return 111;
    case Qt::Key_F1: return 59; case Qt::Key_F2: return 60; case Qt::Key_F3: return 61;
    case Qt::Key_F4: return 62; case Qt::Key_F5: return 63; case Qt::Key_F6: return 64;
    case Qt::Key_F7: return 65; case Qt::Key_F8: return 66; case Qt::Key_F9: return 67;
    case Qt::Key_F10: return 68; case Qt::Key_F11: return 87; case Qt::Key_F12: return 88;
    default: return 0;
    }
}

// The key's plain ASCII letter, for Ctrl shortcuts on any layout.
uint32_t key_letter(int k) {
    if (k >= Qt::Key_A && k <= Qt::Key_Z) return uint32_t('a' + (k - Qt::Key_A));
    if (k >= 0x20 && k < 0x7f) return uint32_t(k);
    return 0;
}

// Sends a key to Rust; true when Rust used it.
bool send_key(int surface, QKeyEvent *e) {
    const QString t = e->text();
    uint32_t ch = 0;
    if (!t.isEmpty()) {
        const QList<uint> u = t.toUcs4();
        if (!u.isEmpty()) ch = u.first();
    }
    const Qt::KeyboardModifiers m = e->modifiers();
    return lb_key(surface, key_code(e->key()), ch, key_letter(e->key()), (m & Qt::ControlModifier) != 0,
                  (m & Qt::ShiftModifier) != 0, (m & Qt::AltModifier) != 0) != 0;
}

// ---------------------------------------------------------------- surfaces

class LiteSurface : public QWidget {
public:
    LiteSurface(int id, QWidget *parent, Qt::WindowFlags flags = {}) : QWidget(parent, flags), id_(id) {
        setMouseTracking(true);
        setFocusPolicy(id == LB_CHROME ? Qt::ClickFocus : Qt::NoFocus);
        setAttribute(Qt::WA_OpaquePaintEvent, id == LB_CHROME || id == LB_HOME);
        if (id == LB_POPUP || id == LB_STATUS) {
            setAttribute(Qt::WA_TranslucentBackground);
            setAttribute(Qt::WA_ShowWithoutActivating, id == LB_STATUS);
        }
    }
    int id() const { return id_; }
    // Hidden by Qt (a click outside a menu), not by Rust.
    bool hiding_by_us = false;

protected:
    void paintEvent(QPaintEvent *e) override {
        const QRect r = e->rect();
        const double s = devicePixelRatioF();
        int dw = 0, dh = 0, stride = 0;
        const uint8_t *px = lb_paint(id_, width(), height(), s, r.x(), r.y(), r.width(), r.height(), &dw, &dh, &stride);
        if (!px || dw <= 0 || dh <= 0) return;
        QImage img(px, dw, dh, stride, QImage::Format_RGBA8888_Premultiplied);
        img.setDevicePixelRatio(s);
        QPainter p(this);
        // The toolbar's corners may be see-through (rounded over the frame's shadow).
        if (testAttribute(Qt::WA_TranslucentBackground) || id_ == LB_CHROME) p.setCompositionMode(QPainter::CompositionMode_Source);
        const QRectF src(r.x() * s, r.y() * s, r.width() * s, r.height() * s);
        p.drawImage(QRectF(r), img, src);
    }
    void mouseMoveEvent(QMouseEvent *e) override { lb_pointer(id_, LB_MOTION, e->position().x(), e->position().y(), 0); }
    void mousePressEvent(QMouseEvent *e) override {
        if (e->button() == Qt::BackButton || e->button() == Qt::ForwardButton) return;
        lb_pointer(id_, LB_PRESS, e->position().x(), e->position().y(), evdev_button(e->button()));
    }
    void mouseReleaseEvent(QMouseEvent *e) override {
        lb_pointer(id_, LB_RELEASE, e->position().x(), e->position().y(), evdev_button(e->button()));
    }
    void mouseDoubleClickEvent(QMouseEvent *e) override {
        // lite-ui counts double clicks itself: a second press.
        lb_pointer(id_, LB_PRESS, e->position().x(), e->position().y(), evdev_button(e->button()));
    }
    void wheelEvent(QWheelEvent *e) override {
        double dy = 0;
        if (!e->pixelDelta().isNull()) dy = -e->pixelDelta().y();
        else dy = -e->angleDelta().y() / 8.0; // 15 per notch, like wl_pointer
        lb_pointer(id_, LB_SCROLL, e->position().x(), dy, 0);
    }
    void enterEvent(QEnterEvent *e) override { lb_pointer(id_, LB_ENTER, e->position().x(), e->position().y(), 0); }
    void leaveEvent(QEvent *) override { lb_pointer(id_, LB_LEAVE, 0, 0, 0); }
    void keyPressEvent(QKeyEvent *e) override {
        if (!send_key(id_, e)) QWidget::keyPressEvent(e);
    }
    void focusInEvent(QFocusEvent *) override { lb_focus(id_, 1); }
    void focusOutEvent(QFocusEvent *) override { lb_focus(id_, 0); }
    void hideEvent(QHideEvent *) override {
        if (id_ == LB_POPUP && !hiding_by_us) lb_focus(LB_POPUP, 0);
        hiding_by_us = false;
    }
    bool focusNextPrevChild(bool) override { return false; } // Tab stays ours
    bool event(QEvent *e) override {
        if (e->type() == QEvent::KeyPress) {
            auto *k = static_cast<QKeyEvent *>(e);
            if (k->key() == Qt::Key_Tab || k->key() == Qt::Key_Backtab) {
                keyPressEvent(k);
                return true;
            }
        }
        return QWidget::event(e);
    }

private:
    int id_;
};

// ---------------------------------------------------------------- the window

struct View;

struct Shell {
    lb_config cfg{};
    QWidget *window = nullptr;
    LiteSurface *chrome = nullptr;
    LiteSurface *home = nullptr;
    LiteSurface *popup = nullptr;
    int popup_kind = -1;
    LiteSurface *status = nullptr;
    QStackedWidget *stack = nullptr;
    QWebEngineProfile *profile = nullptr;
    QWebEngineProfile *incognito = nullptr;
    QHash<uint32_t, QWebEngineView *> views;
    QHash<uint32_t, QPointer<QWebEngineDownloadRequest>> downloads;
    QTimer *timer = nullptr;
    QList<QSocketNotifier *> notifiers;
    bool page_fullscreen = false;
    bool was_fullscreen = false;
    // sway shows the window as a tile: no shadow, no edges to pull.
    bool tiled = false;
};

Shell *g = nullptr;

// How far the resize edges reach out of the card (lite_ui::edges::OUTSIDE).
constexpr int EDGE = 7;
// How much of each side a tile leaves to the gap beside it (lite_ui::edges::PASS).
constexpr int PASS = 4;

class Window : public QWidget {
public:
    Window() : QWidget(nullptr, Qt::FramelessWindowHint) {}

    // The shadow margin now: none in full screen or where the compositor draws it.
    int margin() const {
        if (g->cfg.frame <= 0 || g->tiled || (windowState() & (Qt::WindowFullScreen | Qt::WindowMaximized))) return 0;
        return g->cfg.frame;
    }
    // Lays the card out inside the margin, the page above a strip as tall as
    // the corners' radius (so the page never needs rounding), takes clicks on
    // the card only, and tells Rust the card's size.
    void apply_frame() {
        const int m = margin();
        if (auto *box = qobject_cast<QVBoxLayout *>(layout())) box->setContentsMargins(m, m, m, m + (m ? g->cfg.radius : 0));
        if (QWindow *w = windowHandle()) {
            // QWindow::setMask on Wayland is the input region only; QWidget::setMask
            // would also cut the shadow out of the painting.
            // It reaches a little out of the card, for the edges that resize.
            const int o = qMin(m, EDGE);
            const bool full = windowState() & (Qt::WindowFullScreen | Qt::WindowMaximized);
            if (g->tiled && !full) w->setMask(QRegion(PASS, PASS, width() - 2 * PASS, height() - 2 * PASS));
            else w->setMask(m ? QRegion(m - o, m - o, width() - 2 * (m - o), height() - 2 * (m - o)) : QRegion());
        }
        lb_resize(width() - 2 * m, height() - 2 * m, devicePixelRatioF(), m ? 1 : 0);
    }
    // Keeps the window inside its output's usable area: at the first size, and
    // when the output shrinks (or the window moves to a smaller one). Never grows it.
    void fit_screen(bool first) {
        QScreen *sc = screen() ? screen() : QGuiApplication::primaryScreen();
        if (!sc || isFullScreen()) return;
        const QSize out = sc->geometry().size();
        const int extra = 2 * g->cfg.frame;
        const int want_w = first ? g->cfg.width + extra : width();
        const int want_h = first ? g->cfg.height + extra + g->cfg.radius : height();
        int w = want_w, h = want_h;
        lb_fit_window(want_w, want_h, out.width(), out.height(), &w, &h);
        if (first || w < width() || h < height()) resize(w, h);
    }
    void frame_changed() {
        tile_ = QImage();
        update();
    }

protected:
    void resizeEvent(QResizeEvent *e) override {
        QWidget::resizeEvent(e);
        apply_frame();
    }
    void changeEvent(QEvent *e) override {
        QWidget::changeEvent(e);
        if (e->type() == QEvent::WindowStateChange) apply_frame();
    }
    void closeEvent(QCloseEvent *e) override {
        lb_closing();
        e->accept();
    }
    // The card and its shadow, stretched from lite-ui's tile in nine pieces.
    // Only the margin and the strip under the page show: the parts cover the rest.
    void paintEvent(QPaintEvent *) override {
        const int m = margin();
        if (!m) return;
        const double s = devicePixelRatioF();
        if (tile_.isNull() || tile_scale_ != s) {
            int dw = 0, dh = 0, stride = 0, corner = 0;
            const uint8_t *px = lb_frame_tile(s, &dw, &dh, &stride, &corner);
            if (!px || dw <= 0) return;
            tile_ = QImage(px, dw, dh, stride, QImage::Format_RGBA8888_Premultiplied).copy();
            tile_scale_ = s;
            corner_ = corner;
        }
        QPainter p(this);
        p.setCompositionMode(QPainter::CompositionMode_Source);
        const double k = corner_, tw = tile_.width(), th = tile_.height(), kd = k * s;
        const double W = width(), H = height();
        const double xs[4] = {0, k, W - k, W}, ys[4] = {0, k, H - k, H};
        const double sx[4] = {0, kd, tw - kd, tw}, sy[4] = {0, kd, th - kd, th};
        for (int i = 0; i < 3; i++)
            for (int j = 0; j < 3; j++) {
                if (i == 1 && j == 1) continue; // under the parts (the strip is in the bottom row)
                p.drawImage(QRectF(xs[i], ys[j], xs[i + 1] - xs[i], ys[j + 1] - ys[j]), tile_,
                            QRectF(sx[i], sy[j], sx[i + 1] - sx[i], sy[j + 1] - sy[j]));
            }
    }

private:
    QImage tile_;
    double tile_scale_ = 0;
    int corner_ = 0;
};

// The window's edges resize it with the plain mouse, as in every lite-ui window
// (lite_ui::edges says where they are). It sees the window's mouse events before
// any widget, the page's too.
class EdgeFilter : public QObject {
public:
    explicit EdgeFilter(QObject *parent) : QObject(parent) {}

protected:
    bool eventFilter(QObject *, QEvent *e) override {
        switch (e->type()) {
        case QEvent::MouseMove: {
            auto *me = static_cast<QMouseEvent *>(e);
            // A drag that began in the window goes on over its edges.
            if (me->buttons() != Qt::NoButton) return false;
            const Qt::Edges at = edge(me->position());
            if (at != over_) {
                if (at && !over_) lb_pointer(LB_CHROME, LB_LEAVE, 0, 0, 0);
                cursor(at);
            }
            return bool(at);
        }
        case QEvent::MouseButtonPress: {
            auto *me = static_cast<QMouseEvent *>(e);
            const Qt::Edges at = edge(me->position());
            if (me->button() != Qt::LeftButton || !at) return false;
            // The compositor keeps the pointer until the button is let go.
            cursor({});
            g->window->windowHandle()->startSystemResize(at);
            return true;
        }
        case QEvent::Leave: cursor({}); return false;
        default: return false;
        }
    }

private:
    Qt::Edges edge(QPointF p) const {
        auto *w = static_cast<Window *>(g->window);
        if (g->tiled || (w->windowState() & (Qt::WindowFullScreen | Qt::WindowMaximized))) return {};
        const int m = w->margin();
        return Qt::Edges(lb_edge(w->width() - 2 * m, w->height() - 2 * m, m ? 1 : 0, p.x() - m, p.y() - m));
    }
    void cursor(Qt::Edges at) {
        if (over_) QGuiApplication::restoreOverrideCursor();
        over_ = at;
        if (!at) return;
        const bool down = at & (Qt::TopEdge | Qt::BottomEdge), across = at & (Qt::LeftEdge | Qt::RightEdge);
        const bool fall = at == (Qt::TopEdge | Qt::LeftEdge) || at == (Qt::BottomEdge | Qt::RightEdge);
        QGuiApplication::setOverrideCursor(!across ? Qt::SizeVerCursor : !down ? Qt::SizeHorCursor : fall ? Qt::SizeFDiagCursor : Qt::SizeBDiagCursor);
    }
    Qt::Edges over_;
};

// Where a point of the card is on screen: Rust places popups in card coordinates.
static QPoint card_to_global(QPoint p) {
    const int m = static_cast<Window *>(g->window)->margin();
    return g->window->mapToGlobal(p + QPoint(m, m));
}

// Every request of a profile: Rust's ad blocker, and Google's sign-in UA.
class Interceptor : public QWebEngineUrlRequestInterceptor {
public:
    void interceptRequest(QWebEngineUrlRequestInfo &info) override {
        const QUrl url = info.requestUrl();
        const QByteArray host = url.host().toUtf8();
        if (const char *ua = lb_user_agent(host.constData())) info.setHttpHeader("User-Agent", QByteArray(ua));
        const QByteArray u = url.toString(QUrl::FullyEncoded).toUtf8();
        const QByteArray fp = info.firstPartyUrl().toString(QUrl::FullyEncoded).toUtf8();
        const QByteArray method = info.requestMethod();
        if (lb_block(u.constData(), fp.constData(), int(info.resourceType()), method.constData())) info.block(true);
    }
};

QString download_state(QWebEngineDownloadRequest::DownloadState s) {
    switch (s) {
    case QWebEngineDownloadRequest::DownloadRequested: return QStringLiteral("requested");
    case QWebEngineDownloadRequest::DownloadInProgress: return QStringLiteral("downloading");
    case QWebEngineDownloadRequest::DownloadCompleted: return QStringLiteral("completed");
    case QWebEngineDownloadRequest::DownloadCancelled: return QStringLiteral("cancelled");
    case QWebEngineDownloadRequest::DownloadInterrupted: return QStringLiteral("interrupted");
    }
    return QStringLiteral("requested");
}

void report_download(QWebEngineDownloadRequest *d, bool incognito) {
    QJsonObject o;
    o["id"] = QString::number(d->id());
    o["url"] = d->url().toString();
    o["host"] = d->url().host();
    o["file_name"] = d->downloadFileName();
    o["file_path"] = QDir(d->downloadDirectory()).filePath(d->downloadFileName());
    o["mime"] = d->mimeType();
    o["total"] = double(d->totalBytes());
    o["received"] = double(d->receivedBytes());
    o["state"] = d->isPaused() && d->state() == QWebEngineDownloadRequest::DownloadInProgress ? QStringLiteral("paused")
                                                                                              : download_state(d->state());
    o["error"] = d->interruptReasonString();
    o["incognito"] = incognito;
    const QByteArray j = QJsonDocument(o).toJson(QJsonDocument::Compact);
    lb_download(d->id(), j.constData());
}

// The scripts every page runs (lbh_page_script), by name. Kept here because
// the profiles are made late.
QMap<QString, QString> page_scripts;

void apply_page_script(QWebEngineProfile *p, const QString &name) {
    QWebEngineScriptCollection *all = p->scripts();
    const QList<QWebEngineScript> old = all->find(name);
    for (const QWebEngineScript &s : old) all->remove(s);
    const auto it = page_scripts.constFind(name);
    if (it == page_scripts.constEnd()) return;
    QWebEngineScript s;
    s.setName(name);
    s.setSourceCode(*it);
    s.setInjectionPoint(QWebEngineScript::DocumentCreation);
    s.setWorldId(QWebEngineScript::MainWorld);
    s.setRunsOnSubFrames(true);
    all->insert(s);
}

void install_profile(QWebEngineProfile *p, bool incognito) {
    for (auto it = page_scripts.constBegin(); it != page_scripts.constEnd(); ++it) apply_page_script(p, it.key());
    p->setUrlRequestInterceptor(new Interceptor());
    // Sites treat "QtWebEngine" as an embedded browser: send Chrome's UA alone.
    QString ua = p->httpUserAgent();
    ua.remove(QRegularExpression(QStringLiteral("QtWebEngine/\\S+\\s*")));
    if (g->cfg.ua_suffix && *g->cfg.ua_suffix) ua += QLatin1Char(' ') + QString::fromUtf8(g->cfg.ua_suffix);
    p->setHttpUserAgent(ua.trimmed());
    p->setDownloadPath(QString::fromUtf8(g->cfg.downloads_dir));
    QObject::connect(p, &QWebEngineProfile::downloadRequested, p, [incognito](QWebEngineDownloadRequest *d) {
        QDir().mkpath(d->downloadDirectory());
        g->downloads.insert(d->id(), d);
        auto report = [d, incognito]() { report_download(d, incognito); };
        QObject::connect(d, &QWebEngineDownloadRequest::receivedBytesChanged, d, report);
        QObject::connect(d, &QWebEngineDownloadRequest::totalBytesChanged, d, report);
        QObject::connect(d, &QWebEngineDownloadRequest::stateChanged, d, report);
        QObject::connect(d, &QWebEngineDownloadRequest::isPausedChanged, d, report);
        d->accept();
        report();
    });
}

void emit_view(uint32_t id, int kind, const QString &text, double num) {
    const QByteArray t = text.toUtf8();
    lb_view_event(id, kind, t.constData(), num);
}

void report_nav(uint32_t id, QWebEngineView *v) {
    const int bits = (v->history()->canGoBack() ? 1 : 0) | (v->history()->canGoForward() ? 2 : 0);
    emit_view(id, LB_V_NAV, QString(), bits);
}

QWebEngineView *make_view(uint32_t id, bool incognito);

void set_page_fullscreen(bool on) {
    if (g->page_fullscreen == on) return;
    g->page_fullscreen = on;
    g->chrome->setVisible(!on);
    if (on) {
        g->was_fullscreen = g->window->isFullScreen();
        g->window->showFullScreen();
    } else if (!g->was_fullscreen) {
        g->window->showNormal();
    }
}

// Sign-ins handed from one computer to another (docs/sync.md). Cookies that last until the
// browser is closed are in no file: lite-sync asks for them, and gives the ones of the
// other computer to the browser that starts next. Both files are in the memory of
// $XDG_RUNTIME_DIR, for this user only, and live a moment.
QString passing_file(const char *name) {
    return QString::fromLocal8Bit(qgetenv("XDG_RUNTIME_DIR")) + QStringLiteral("/lite/") + QLatin1String(name);
}

void take_cookies(QWebEngineProfile *p) {
    QFile f(passing_file("browser-cookies-in.json"));
    if (!f.open(QIODevice::ReadOnly)) return;
    const QJsonArray all = QJsonDocument::fromJson(f.readAll()).array();
    f.close();
    f.remove();
    for (const QJsonValue &v : all) {
        const QJsonObject o = v.toObject();
        const QString domain = o.value(QStringLiteral("domain")).toString();
        const QString path = o.value(QStringLiteral("path")).toString();
        const bool secure = o.value(QStringLiteral("secure")).toBool();
        const QString same = o.value(QStringLiteral("same_site")).toString();
        QNetworkCookie c(o.value(QStringLiteral("name")).toString().toUtf8(), o.value(QStringLiteral("value")).toString().toUtf8());
        c.setPath(path);
        c.setSecure(secure);
        c.setHttpOnly(o.value(QStringLiteral("http_only")).toBool());
        if (same == QLatin1String("lax")) c.setSameSitePolicy(QNetworkCookie::SameSite::Lax);
        if (same == QLatin1String("strict")) c.setSameSitePolicy(QNetworkCookie::SameSite::Strict);
        if (same == QLatin1String("none")) c.setSameSitePolicy(QNetworkCookie::SameSite::None);
        QString host = domain;
        if (host.startsWith(QLatin1Char('.'))) {
            c.setDomain(domain);
            host.remove(0, 1);
        }
        QUrl from;
        from.setScheme(secure ? QStringLiteral("https") : QStringLiteral("http"));
        from.setHost(host);
        from.setPath(path);
        p->cookieStore()->setCookie(c, from);
    }
}

void write_cookies(const QJsonArray &all) {
    const QString path = passing_file("browser-cookies-out.json"), tmp = path + QStringLiteral(".tmp");
    QFile::remove(tmp);
    QFile f(tmp);
    if (!f.open(QIODevice::WriteOnly | QIODevice::NewOnly, QFile::ReadOwner | QFile::WriteOwner)) return;
    f.write(QJsonDocument(all).toJson(QJsonDocument::Compact));
    f.close();
    QFile::rename(tmp, path);
}

// The profiles are made with the first page that needs one: Chromium (its
// zygote processes, about 100 MB) starts only then, never for the start page.
QWebEngineProfile *profile_for(bool incognito) {
    if (incognito) {
        if (!g->incognito) {
            g->incognito = new QWebEngineProfile(qApp); // off the record: nothing on disk
            install_profile(g->incognito, true);
        }
        return g->incognito;
    }
    if (!g->profile) {
        const QString data = QString::fromUtf8(g->cfg.data_dir);
        g->profile = new QWebEngineProfile(QStringLiteral("lite-browser"), qApp);
        g->profile->setPersistentStoragePath(data + QStringLiteral("/qtwebengine"));
        g->profile->setCachePath(QDir::homePath() + QStringLiteral("/.cache/lite/browser"));
        g->profile->setPersistentCookiesPolicy(QWebEngineProfile::AllowPersistentCookies);
        if (g->cfg.software) g->profile->setHttpCacheMaximumSize(64 * 1024 * 1024);
        install_profile(g->profile, false);
        take_cookies(g->profile);
    }
    return g->profile;
}

QWebEngineView *make_view(uint32_t id, bool incognito) {
    auto *v = new QWebEngineView(profile_for(incognito), g->stack);
    v->setContextMenuPolicy(Qt::CustomContextMenu);
    QWebEnginePage *page = v->page();
    QWebEngineSettings *s = page->settings();
    s->setAttribute(QWebEngineSettings::FullScreenSupportEnabled, true);
    s->setAttribute(QWebEngineSettings::JavascriptCanOpenWindows, true);
    s->setAttribute(QWebEngineSettings::ScrollAnimatorEnabled, !g->cfg.software);
    s->setAttribute(QWebEngineSettings::PdfViewerEnabled, true);
    s->setAttribute(QWebEngineSettings::FocusOnNavigationEnabled, true);
    page->setBackgroundColor(Qt::white);
    QObject::connect(v, &QWebEngineView::urlChanged, v, [id, v](const QUrl &u) {
        emit_view(id, LB_V_URL, u.toString(), 0);
        report_nav(id, v);
    });
    QObject::connect(v, &QWebEngineView::titleChanged, v, [id](const QString &t) { emit_view(id, LB_V_TITLE, t, 0); });
    QObject::connect(v, &QWebEngineView::loadStarted, v, [id]() { emit_view(id, LB_V_LOAD_START, QString(), 0); });
    QObject::connect(v, &QWebEngineView::loadProgress, v, [id](int p) { emit_view(id, LB_V_LOAD_PROGRESS, QString(), p); });
    QObject::connect(v, &QWebEngineView::loadFinished, v, [id, v](bool ok) {
        emit_view(id, LB_V_LOAD_DONE, v->url().toString(), ok ? 1 : 0);
        report_nav(id, v);
    });
    QObject::connect(page, &QWebEnginePage::linkHovered, v, [id](const QString &u) { emit_view(id, LB_V_HOVER, u, 0); });
    QObject::connect(page, &QWebEnginePage::recentlyAudibleChanged, v, [id](bool on) { emit_view(id, LB_V_AUDIO, QString(), on); });
    QObject::connect(page, &QWebEnginePage::windowCloseRequested, v, [id]() { emit_view(id, LB_V_CLOSE, QString(), 0); });
    QObject::connect(page, &QWebEnginePage::renderProcessTerminated, v,
                     [id](QWebEnginePage::RenderProcessTerminationStatus st, int) {
                         if (st != QWebEnginePage::NormalTerminationStatus) emit_view(id, LB_V_CRASH, QString(), int(st));
                     });
    QObject::connect(page, &QWebEnginePage::findTextFinished, v, [id](const QWebEngineFindTextResult &r) {
        emit_view(id, LB_V_FIND, QString::number(r.activeMatch()), r.numberOfMatches());
    });
    QObject::connect(page, &QWebEnginePage::pdfPrintingFinished, v, [id](const QString &path, bool ok) {
        emit_view(id, LB_V_PRINTED, path, ok ? 1 : 0);
    });
    QObject::connect(page, &QWebEnginePage::fullScreenRequested, v, [id](QWebEngineFullScreenRequest req) {
        req.accept();
        set_page_fullscreen(req.toggleOn());
        emit_view(id, LB_V_FULLSCREEN, QString(), req.toggleOn() ? 1 : 0);
    });
    QObject::connect(page, &QWebEnginePage::iconChanged, v, [id](const QIcon &icon) {
        if (icon.isNull()) return;
        const QString dir = QString::fromUtf8(g->cfg.data_dir) + QStringLiteral("/icons");
        QDir().mkpath(dir);
        const QString path = dir + QStringLiteral("/tab-%1.png").arg(id);
        if (icon.pixmap(32, 32).save(path, "PNG")) emit_view(id, LB_V_ICON, path, 0);
    });
    QObject::connect(page, &QWebEnginePage::newWindowRequested, v, [id, incognito](QWebEngineNewWindowRequest &req) {
        const bool background = req.destination() == QWebEngineNewWindowRequest::InNewBackgroundTab;
        const QByteArray u = req.requestedUrl().toString().toUtf8();
        const uint32_t nid = lb_new_tab(id, u.constData(), background ? 1 : 0);
        if (!nid) return;
        QWebEngineView *nv = make_view(nid, incognito);
        g->views.insert(nid, nv);
        req.openIn(nv->page());
        emit_view(nid, LB_V_CREATED, req.requestedUrl().toString(), 0);
    });
    QObject::connect(page, &QWebEnginePage::permissionRequested, v, [](QWebEnginePermission p) {
        // No prompt yet: nothing a page asks for (camera, microphone, place,
        // notifications) is given. Full screen and clipboard writes need none.
        p.deny();
    });
    QObject::connect(v, &QWidget::customContextMenuRequested, v, [id, v](const QPoint &pos) {
        QWebEngineContextMenuRequest *r = v->lastContextMenuRequest();
        QJsonObject o;
        const QPoint at = v->mapTo(g->window, pos);
        o["x"] = at.x();
        o["y"] = at.y();
        if (r) {
            o["link"] = r->linkUrl().toString();
            o["selection"] = r->selectedText();
            o["editable"] = r->isContentEditable();
            o["media"] = r->mediaUrl().toString();
        }
        emit_view(id, LB_V_CONTEXT, QString::fromUtf8(QJsonDocument(o).toJson(QJsonDocument::Compact)), 0);
    });
    g->stack->addWidget(v);
    return v;
}

QWebEngineView *view(uint32_t id) { return g->views.value(id, nullptr); }

// Keys typed while the page has focus: the browser's shortcuts first.
class KeyFilter : public QObject {
protected:
    bool eventFilter(QObject *obj, QEvent *e) override {
        if (e->type() == QEvent::KeyPress) {
            auto *k = static_cast<QKeyEvent *>(e);
            // Our own surfaces get their keys directly.
            if (dynamic_cast<LiteSurface *>(obj)) return false;
            auto *w = qobject_cast<QWidget *>(obj);
            if (!w || w->window() != g->window) return false;
            const Qt::KeyboardModifiers m = k->modifiers();
            const bool candidate = (m & (Qt::ControlModifier | Qt::AltModifier)) || key_code(k->key()) == 1 ||
                                   (k->key() >= Qt::Key_F1 && k->key() <= Qt::Key_F12);
            if (candidate && send_key(-1, k)) return true;
        } else if (e->type() == QEvent::MouseButtonPress) {
            auto *me = static_cast<QMouseEvent *>(e);
            if (me->button() == Qt::BackButton || me->button() == Qt::ForwardButton) {
                const uint32_t code = me->button() == Qt::BackButton ? 158 : 159; // KEY_BACK, KEY_FORWARD
                if (lb_key(-1, code, 0, 0, 0, 0, 0)) return true;
            }
        }
        return false;
    }
};

} // namespace

// ---------------------------------------------------------------- C interface

extern "C" {

void lbh_update(int surface, double x, double y, double w, double h) {
    if (surface == LB_FRAME) {
        static_cast<Window *>(g->window)->frame_changed();
        return;
    }
    LiteSurface *s = surface == LB_CHROME ? g->chrome : surface == LB_HOME ? g->home : surface == LB_POPUP ? g->popup : g->status;
    if (!s || !s->isVisible()) return;
    if (w <= 0 || h <= 0) {
        s->update();
        return;
    }
    s->update(QRectF(x, y, w, h).toAlignedRect().adjusted(-1, -1, 1, 1));
}

void lbh_layout(int chrome_h, int find_h) {
    g->chrome->setFixedHeight(chrome_h + find_h);
}

void lbh_view_create(uint32_t id, int incognito) {
    if (view(id)) return;
    g->views.insert(id, make_view(id, incognito != 0));
}

void lbh_view_close(uint32_t id) {
    QWebEngineView *v = g->views.take(id);
    if (!v) return;
    g->stack->removeWidget(v);
    v->deleteLater();
}

void lbh_view_show(int64_t id) {
    QWidget *w = id < 0 ? static_cast<QWidget *>(g->home) : view(uint32_t(id));
    if (!w) w = g->home;
    g->stack->setCurrentWidget(w);
}

void lbh_view_load(uint32_t id, const char *url) {
    if (QWebEngineView *v = view(id)) v->load(QUrl::fromUserInput(QString::fromUtf8(url)));
}

void lbh_view_act(uint32_t id, int action) {
    QWebEngineView *v = view(id);
    if (!v) return;
    QWebEnginePage *p = v->page();
    switch (action) {
    case LB_A_BACK: v->back(); break;
    case LB_A_FORWARD: v->forward(); break;
    case LB_A_RELOAD: v->reload(); break;
    case LB_A_RELOAD_HARD: p->triggerAction(QWebEnginePage::ReloadAndBypassCache); break;
    case LB_A_STOP: v->stop(); break;
    case LB_A_COPY: p->triggerAction(QWebEnginePage::Copy); break;
    case LB_A_PASTE: p->triggerAction(QWebEnginePage::Paste); break;
    case LB_A_CUT: p->triggerAction(QWebEnginePage::Cut); break;
    case LB_A_SELECT_ALL: p->triggerAction(QWebEnginePage::SelectAll); break;
    case LB_A_FIND_CLEAR: p->findText(QString()); break;
    case LB_A_EXIT_FULLSCREEN: p->triggerAction(QWebEnginePage::ExitFullScreen); break;
    case LB_A_FOCUS: v->setFocus(); break;
    case LB_A_COPY_LINK: p->triggerAction(QWebEnginePage::CopyLinkToClipboard); break;
    case LB_A_OPEN_LINK_TAB: p->triggerAction(QWebEnginePage::OpenLinkInNewTab); break;
    case LB_A_SAVE_LINK: p->triggerAction(QWebEnginePage::DownloadLinkToDisk); break;
    default: break;
    }
}

void lbh_view_zoom(uint32_t id, double factor) {
    if (QWebEngineView *v = view(id)) v->setZoomFactor(factor);
}

void lbh_view_find(uint32_t id, const char *text, int backwards) {
    QWebEngineView *v = view(id);
    if (!v) return;
    QWebEnginePage::FindFlags f;
    if (backwards) f |= QWebEnginePage::FindBackward;
    v->page()->findText(QString::fromUtf8(text), f);
}

void lbh_view_js(uint32_t id, const char *js, uint64_t token) {
    QWebEngineView *v = view(id);
    if (!v) {
        if (token) lb_js_result(token, "");
        return;
    }
    v->page()->runJavaScript(QString::fromUtf8(js), QWebEngineScript::ApplicationWorld, [token](const QVariant &r) {
        if (!token) return;
        QByteArray out;
        if (r.typeId() == QMetaType::QString) out = r.toString().toUtf8();
        else out = QJsonDocument::fromVariant(r).toJson(QJsonDocument::Compact);
        lb_js_result(token, out.constData());
    });
}

void lbh_page_script(const char *name, const char *source) {
    const QString n = QString::fromUtf8(name);
    if (source) page_scripts.insert(n, QString::fromUtf8(source));
    else page_scripts.remove(n);
    if (!g) return;
    for (QWebEngineProfile *p : {g->profile, g->incognito})
        if (p) apply_page_script(p, n);
}

void lbh_view_state(uint32_t id, int state) {
    QWebEngineView *v = view(id);
    if (!v) return;
    using L = QWebEnginePage::LifecycleState;
    const L want = state == 2 ? L::Discarded : state == 1 ? L::Frozen : L::Active;
    // Discarding needs a frozen page first; Qt refuses the state for a page
    // on screen.
    if (want == L::Discarded && v->page()->lifecycleState() == L::Active) v->page()->setLifecycleState(L::Frozen);
    v->page()->setLifecycleState(want);
}

void lbh_view_print(uint32_t id, const char *pdf_path) {
    if (QWebEngineView *v = view(id)) v->page()->printToPdf(QString::fromUtf8(pdf_path));
}

void lbh_popup(int kind, double x, double y, double w, double h) {
    if (w <= 0 || h <= 0) {
        if (g->popup && g->popup->isVisible()) {
            g->popup->hiding_by_us = true;
            g->popup->hide();
        }
        return;
    }
    if (!g->popup || g->popup_kind != kind) {
        if (g->popup) {
            g->popup->hiding_by_us = true;
            g->popup->hide();
            g->popup->deleteLater();
        }
        const Qt::WindowFlags f = (kind == LB_P_MENU ? Qt::Popup : Qt::ToolTip) | Qt::FramelessWindowHint |
                                  Qt::NoDropShadowWindowHint;
        g->popup = new LiteSurface(LB_POPUP, g->window, f);
        g->popup_kind = kind;
    }
    const QRect r = QRectF(x, y, w, h).toAlignedRect();
    g->popup->resize(r.size());
    g->popup->move(card_to_global(r.topLeft()));
    if (!g->popup->isVisible()) g->popup->show();
    g->popup->update();
}

void lbh_status(double x, double y, double w, double h) {
    if (w <= 0 || h <= 0) {
        if (g->status) g->status->hide();
        return;
    }
    if (!g->status) {
        g->status = new LiteSurface(LB_STATUS, g->window, Qt::ToolTip | Qt::FramelessWindowHint | Qt::NoDropShadowWindowHint);
        g->status->setAttribute(Qt::WA_TransparentForMouseEvents);
    }
    const QRect r = QRectF(x, y, w, h).toAlignedRect();
    g->status->resize(r.size());
    g->status->move(card_to_global(r.topLeft()));
    g->status->show();
    g->status->update();
}

void lbh_focus(int target) {
    if (target == 0) {
        g->chrome->setFocus(Qt::OtherFocusReason);
    } else if (auto *v = qobject_cast<QWebEngineView *>(g->stack->currentWidget())) {
        v->setFocus(Qt::OtherFocusReason);
    } else {
        g->chrome->clearFocus();
        g->window->setFocus(Qt::OtherFocusReason);
    }
}

void lbh_window(int op) {
    switch (op) {
    case LB_W_CLOSE: g->window->close(); break;
    case LB_W_FULLSCREEN:
        if (g->page_fullscreen) {
            if (auto *v = qobject_cast<QWebEngineView *>(g->stack->currentWidget()))
                v->page()->triggerAction(QWebEnginePage::ExitFullScreen);
        } else if (g->window->isFullScreen()) {
            g->window->showNormal();
        } else {
            g->window->showFullScreen();
        }
        break;
    case LB_W_MOVE:
        if (QWindow *w = g->window->windowHandle()) w->startSystemMove();
        break;
    case LB_W_TILED:
    case LB_W_FLOATS:
        g->tiled = op == LB_W_TILED;
        static_cast<Window *>(g->window)->apply_frame();
        g->window->update();
        break;
    case LB_W_RAISE:
        g->window->show();
        g->window->raise();
        g->window->activateWindow();
        break;
    }
}

int lbh_is_fullscreen(void) { return g->window->isFullScreen() ? 1 : 0; }

void lbh_clip_set(const char *text) { QGuiApplication::clipboard()->setText(QString::fromUtf8(text)); }

char *lbh_clip_get(void) {
    const QByteArray t = QGuiApplication::clipboard()->text().toUtf8();
    return strdup(t.constData());
}

void lbh_free(char *p) { free(p); }

void lbh_download(uint32_t id, int op) {
    QWebEngineDownloadRequest *d = g->downloads.value(id);
    if (!d) return;
    if (op == 0) d->cancel();
    else if (op == 1) d->pause();
    else d->resume();
}

void lbh_cursor(int surface, int shape) {
    LiteSurface *s = surface == LB_CHROME ? g->chrome : surface == LB_HOME ? g->home : g->popup;
    if (!s) return;
    s->setCursor(shape == LB_C_HAND ? Qt::PointingHandCursor : shape == LB_C_TEXT ? Qt::IBeamCursor : Qt::ArrowCursor);
}

void lbh_watch_fd(int fd, int index) {
    auto *n = new QSocketNotifier(fd, QSocketNotifier::Read, g->window);
    QObject::connect(n, &QSocketNotifier::activated, n, [index]() { lb_fd_ready(index); });
    g->notifiers.append(n);
}

void lbh_timer(int ms) {
    if (ms < 0) {
        g->timer->stop();
        return;
    }
    g->timer->start(ms);
}

void lbh_set_title(const char *title) { g->window->setWindowTitle(QString::fromUtf8(title)); }

void lbh_quit(void) { QCoreApplication::quit(); }

void lbh_cookies(void) {
    // Without a page there was no session yet, and no cookies of one.
    if (!g || !g->profile) return write_cookies(QJsonArray());
    auto *all = new QMap<QByteArray, QJsonObject>;
    QWebEngineCookieStore *store = g->profile->cookieStore();
    const auto heard = QObject::connect(store, &QWebEngineCookieStore::cookieAdded, store, [all](const QNetworkCookie &c) {
        if (!c.isSessionCookie()) return;
        QString same;
        switch (c.sameSitePolicy()) {
        case QNetworkCookie::SameSite::Lax: same = QStringLiteral("lax"); break;
        case QNetworkCookie::SameSite::Strict: same = QStringLiteral("strict"); break;
        case QNetworkCookie::SameSite::None: same = QStringLiteral("none"); break;
        default: break;
        }
        all->insert(c.domain().toUtf8() + '\n' + c.path().toUtf8() + '\n' + c.name(),
                    QJsonObject{{QStringLiteral("name"), QString::fromUtf8(c.name())},
                                {QStringLiteral("value"), QString::fromUtf8(c.value())},
                                {QStringLiteral("domain"), c.domain()},
                                {QStringLiteral("path"), c.path()},
                                {QStringLiteral("secure"), c.isSecure()},
                                {QStringLiteral("http_only"), c.isHttpOnly()},
                                {QStringLiteral("same_site"), same}});
    });
    store->loadAllCookies();
    // Qt does not say which one was the last.
    QTimer::singleShot(600, store, [all, heard]() {
        QObject::disconnect(heard);
        QJsonArray out;
        for (const QJsonObject &o : std::as_const(*all)) out.append(o);
        delete all;
        write_cookies(out);
    });
}

int lbh_run(int argc, char **argv, const lb_config *cfg) {
    static Shell shell;
    g = &shell;
    g->cfg = *cfg;
    if (cfg->chromium_flags && *cfg->chromium_flags) {
        QByteArray flags = qgetenv("QTWEBENGINE_CHROMIUM_FLAGS");
        if (!flags.isEmpty()) flags += ' ';
        flags += cfg->chromium_flags;
        qputenv("QTWEBENGINE_CHROMIUM_FLAGS", flags);
    }
    if (cfg->software) {
        // No GPU: Qt Quick draws in software and Chromium composites on the CPU.
        // Set through the API too: Qt WebEngine asks it before probing the GPU
        // (which would load Mesa, LLVM and the Vulkan drivers, about 45 MB).
        qputenv("QT_QUICK_BACKEND", "software");
        QQuickWindow::setGraphicsApi(QSGRendererInterface::Software);
    }
    QCoreApplication::setAttribute(Qt::AA_ShareOpenGLContexts);
    QApplication::setDesktopFileName(QString::fromUtf8(cfg->app_id));
    static int qt_argc = argc;
    QApplication app(qt_argc, argv);
    app.setApplicationName(QString::fromUtf8(cfg->app_id));
    app.setQuitOnLastWindowClosed(true);

    auto *win = new Window();
    g->window = win;
    // The window draws its card's shadow around it: see-through there.
    if (cfg->frame > 0) win->setAttribute(Qt::WA_TranslucentBackground);
    win->setWindowTitle(QString::fromUtf8(cfg->title));
    win->fit_screen(true);
    auto *box = new QVBoxLayout(win);
    box->setContentsMargins(0, 0, 0, 0);
    box->setSpacing(0);
    g->chrome = new LiteSurface(LB_CHROME, win);
    g->chrome->setFixedHeight(84);
    g->stack = new QStackedWidget(win);
    // Its pages cover it: the window's frame is not repainted under them.
    g->stack->setAttribute(Qt::WA_OpaquePaintEvent);
    g->home = new LiteSurface(LB_HOME, g->stack);
    g->stack->addWidget(g->home);
    box->addWidget(g->chrome);
    box->addWidget(g->stack, 1);

    g->timer = new QTimer(win);
    g->timer->setSingleShot(true);
    QObject::connect(g->timer, &QTimer::timeout, g->timer, []() { lb_tick(); });
    app.installEventFilter(new KeyFilter());

    lb_started();
    win->show();
    if (QWindow *w = win->windowHandle()) w->installEventFilter(new EdgeFilter(win));
    win->apply_frame();
    // A smaller output, or the window on another one: fit again.
    auto watch = [win](QScreen *sc) {
        if (sc) QObject::connect(sc, &QScreen::geometryChanged, win, [win]() { win->fit_screen(false); });
    };
    watch(win->screen());
    QObject::connect(win->windowHandle(), &QWindow::screenChanged, win, [win, watch](QScreen *sc) {
        watch(sc);
        win->fit_screen(false);
    });
    const int code = app.exec();
    for (QWebEngineView *v : g->views) delete v;
    g->views.clear();
    delete win;
    return code;
}

} // extern "C"
