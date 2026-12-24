// lite-browser: the C interface between the Rust app and the Qt shell.
//
// Rust owns the state and draws every part of the window with lite-ui; the Qt
// shell owns the window, the Qt WebEngine pages and the popups, and forwards
// input. Functions named lb_* are Rust's (called by the shell); lbh_* are the
// shell's (called by Rust). Everything runs on the Qt thread except
// lb_block and lb_user_agent, which QtWebEngine calls on its IO thread.
#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// Surfaces Rust paints.
// LB_FRAME is not painted by lb_paint: lbh_update(LB_FRAME) says the frame tile changed.
enum { LB_CHROME = 0, LB_HOME = 1, LB_POPUP = 2, LB_STATUS = 3, LB_FRAME = 4 };

// Pointer event kinds.
enum { LB_ENTER = 0, LB_LEAVE = 1, LB_MOTION = 2, LB_PRESS = 3, LB_RELEASE = 4, LB_SCROLL = 5 };

// One HTML graphic, offscreen, to stdout: RGBA frames or one PNG (graphic.cpp).
int lbh_graphic(const char *html, int width, int height, int fps, double duration, double at, int png);

// Page events (lb_view_event).
enum {
    LB_V_URL = 0, LB_V_TITLE = 1, LB_V_LOAD_START = 2, LB_V_LOAD_PROGRESS = 3, LB_V_LOAD_DONE = 4,
    LB_V_NAV = 5, LB_V_HOVER = 6, LB_V_FIND = 7, LB_V_FULLSCREEN = 8, LB_V_CLOSE = 9, LB_V_ICON = 10,
    LB_V_AUDIO = 11, LB_V_CRASH = 12, LB_V_ZOOM = 13, LB_V_CONTEXT = 14, LB_V_CREATED = 15,
    LB_V_PRINTED = 16
};

// Page actions (lbh_view_act).
enum {
    LB_A_BACK = 0, LB_A_FORWARD = 1, LB_A_RELOAD = 2, LB_A_STOP = 3, LB_A_COPY = 4, LB_A_PASTE = 5,
    LB_A_CUT = 6, LB_A_SELECT_ALL = 7, LB_A_FIND_CLEAR = 8, LB_A_EXIT_FULLSCREEN = 9, LB_A_FOCUS = 10,
    LB_A_COPY_LINK = 11, LB_A_OPEN_LINK_TAB = 12, LB_A_SAVE_LINK = 13, LB_A_RELOAD_HARD = 14
};

// Window operations (lbh_window).
enum { LB_W_CLOSE = 0, LB_W_FULLSCREEN = 1, LB_W_MOVE = 2, LB_W_RAISE = 3, LB_W_TILED = 4, LB_W_FLOATS = 5 };

// Popup kinds (lbh_popup): a menu grabs the pointer and keyboard; a list
// shown under the address bar does not (typing goes on in the field).
enum { LB_P_MENU = 0, LB_P_LIST = 1 };

// Cursor shapes.
enum { LB_C_ARROW = 0, LB_C_HAND = 1, LB_C_TEXT = 2 };

// Startup options the shell needs before Qt WebEngine starts.
typedef struct {
    const char *data_dir;       // profile storage: <data>/qtwebengine
    const char *downloads_dir;  // where downloads land
    const char *chromium_flags; // extra Chromium switches (tier, Widevine, colour scheme)
    const char *app_id;         // the Wayland app id
    const char *title;
    int width, height;          // first size (logical pixels)
    int software;               // 1: no GPU (Qt Quick software backend, --disable-gpu)
    const char *ua_suffix;      // appended to the default User-Agent ("" for none)
    int frame;                  // shadow margin around the card (0: the compositor draws it)
    int radius;                 // card corner radius: the strip kept under the page
} lb_config;

// The shell's entry point: runs the Qt event loop; returns its exit code.
int lbh_run(int argc, char **argv, const lb_config *cfg);

// ---- shell functions Rust calls ----
void lbh_update(int surface, double x, double y, double w, double h);
void lbh_layout(int chrome_h, int find_h);
void lbh_view_create(uint32_t id, int incognito);
void lbh_view_close(uint32_t id);
void lbh_view_show(int64_t id);                 // -1: the home surface
void lbh_view_load(uint32_t id, const char *url);
void lbh_view_act(uint32_t id, int action);
void lbh_view_zoom(uint32_t id, double factor);
void lbh_view_find(uint32_t id, const char *text, int backwards);
void lbh_view_js(uint32_t id, const char *js, uint64_t token);
void lbh_view_state(uint32_t id, int state);    // 0 active, 1 frozen, 2 discarded
void lbh_view_print(uint32_t id, const char *pdf_path);
void lbh_popup(int kind, double x, double y, double w, double h); // w <= 0 hides it
void lbh_status(double x, double y, double w, double h);           // the link preview; w <= 0 hides it
void lbh_focus(int target);                     // 0 the chrome, 1 the page (or home)
void lbh_window(int op);
int lbh_is_fullscreen(void);
void lbh_clip_set(const char *text);
char *lbh_clip_get(void);                       // free with lbh_free
void lbh_free(char *p);
void lbh_download(uint32_t id, int op);         // 0 cancel, 1 pause, 2 resume
void lbh_cursor(int surface, int shape);
void lbh_watch_fd(int fd, int index);
void lbh_timer(int ms);                         // one lb_tick after ms (< 0 cancels)
void lbh_set_title(const char *title);
// A script run at document creation in every frame, in the page's own world;
// source NULL takes it away. Pages get the change with their next load.
void lbh_page_script(const char *name, const char *source);
void lbh_quit(void);
// Writes the cookies of this session for lite-sync, which deletes the file at once.
void lbh_cookies(void);

// ---- Rust functions the shell calls ----
const uint8_t *lb_paint(int surface, int w, int h, double scale, double rx, double ry, double rw, double rh,
                        int *dev_w, int *dev_h, int *stride);
void lb_pointer(int surface, int kind, double x, double y, int button);
// surface -1: a key typed in the page; returns 1 when the browser used it.
int lb_key(int surface, uint32_t code, uint32_t ch, uint32_t letter, int ctrl, int shift, int alt);
void lb_focus(int surface, int on);
// The card's size (the window without its shadow margin); framed: the window
// draws its own card and shadow.
void lb_resize(int w, int h, double scale, int framed);
// The edge that resizes the window at a point of the card: Qt::Edges, 0 for none.
int lb_edge(int w, int h, int framed, double x, double y);
// The outer size a window wanting want_w x want_h gets on a screen_w x screen_h
// output (lite-ui's rule: clear of the top bar, a small gap around).
void lb_fit_window(int want_w, int want_h, int screen_w, int screen_h, int *w, int *h);
// The frame's nine-piece tile: device pixels, corner = a corner piece's side (logical).
const uint8_t *lb_frame_tile(double scale, int *dev_w, int *dev_h, int *stride, int *corner);
void lb_view_event(uint32_t id, int kind, const char *text, double num);
uint32_t lb_new_tab(uint32_t opener, const char *url, int background);
void lb_download(uint32_t id, const char *json);
void lb_js_result(uint64_t token, const char *text);
void lb_fd_ready(int index);
void lb_tick(void);
void lb_closing(void);
int lb_block(const char *url, const char *first_party, int resource_type, const char *method);
const char *lb_user_agent(const char *host);
void lb_started(void);

#ifdef __cplusplus
}
#endif
