// litehtml behind a C interface: it asks for text sizes and picture sizes, and
// tells what to draw as a list of plain commands.

#include <litehtml.h>
#include <cstdint>
#include <cstring>

using namespace litehtml;

extern "C" {
struct LmCmd {
	int32_t kind; // 0 fill, 1 border, 2 text, 3 picture, 4 marker, 5 clip, 6 unclip, 7 gradient
	int32_t font;
	uint32_t color; // rgba
	uint32_t color2;
	const char* text;
	float box[4];
	float clip[4];
	float radius[4]; // corners from the top left, clockwise
	float widths[4]; // top right bottom left; a gradient's line
	uint32_t colors[4];
	int32_t flags;
};
struct LmHost {
	void* me;
	// Metrics: ascent, descent, x height, width of a zero.
	int32_t (*font)(void*, const char* family, float size, int32_t weight, int32_t italic, int32_t line, float* metrics);
	float (*width)(void*, const char* text, int32_t font);
	int32_t (*picture)(void*, const char* url, float* w, float* h);
	void (*draw)(void*, const LmCmd*);
};
}

static uint32_t rgba(const web_color& c) { return (uint32_t(c.red) << 24) | (uint32_t(c.green) << 16) | (uint32_t(c.blue) << 8) | c.alpha; }
static void set(float* to, const position& p) { to[0] = p.x; to[1] = p.y; to[2] = p.width; to[3] = p.height; }
static void corners(float* to, const border_radiuses& r) { to[0] = r.top_left_x; to[1] = r.top_right_x; to[2] = r.bottom_right_x; to[3] = r.bottom_left_x; }

struct Page : document_container {
	LmHost host;
	document::ptr doc;
	float view = 600;
	std::string clicked;

	void out(LmCmd& c) { host.draw(host.me, &c); }

	uint_ptr create_font(const font_description& d, const document*, font_metrics* fm) override {
		float m[4] = {0};
		int32_t id = host.font(host.me, d.family.c_str(), d.size, d.weight, d.style == font_style_italic, d.decoration_line, m);
		if (fm) {
			fm->font_size = d.size;
			fm->ascent = m[0];
			fm->descent = m[1];
			fm->height = m[0] + m[1];
			fm->x_height = m[2];
			fm->ch_width = m[3];
			fm->draw_spaces = d.decoration_line != text_decoration_line_none;
			fm->sub_shift = d.size / 5;
			fm->super_shift = d.size / 3;
		}
		return uint_ptr(id + 1);
	}
	void delete_font(uint_ptr) override {}
	pixel_t text_width(const char* t, uint_ptr f) override { return host.width(host.me, t, int32_t(f) - 1); }
	void draw_text(uint_ptr, const char* t, uint_ptr f, web_color c, const position& p) override {
		LmCmd o{};
		o.kind = 2; o.font = int32_t(f) - 1; o.color = rgba(c); o.text = t;
		set(o.box, p);
		out(o);
	}
	pixel_t pt_to_px(float pt) const override { return pt * 96 / 72; }
	pixel_t get_default_font_size() const override { return 16; }
	const char* get_default_font_name() const override { return "Arial"; }
	void draw_list_marker(uint_ptr, const list_marker& m) override {
		if (m.marker_type == list_style_type_none) return;
		LmCmd o{};
		o.kind = 4; o.color = rgba(m.color); o.font = int32_t(m.font) - 1; o.flags = int32_t(m.marker_type); o.color2 = uint32_t(m.index);
		set(o.box, m.pos);
		out(o);
	}
	void load_image(const char*, const char*, bool) override {}
	void get_image_size(const char* src, const char*, size& sz) override {
		float w = 0, h = 0;
		if (src && host.picture(host.me, src, &w, &h)) { sz.width = w; sz.height = h; }
		else { sz.width = 0; sz.height = 0; }
	}
	void layer(LmCmd& o, const background_layer& l) {
		set(o.box, l.border_box);
		set(o.clip, l.clip_box);
		corners(o.radius, l.border_radius);
	}
	void draw_image(uint_ptr, const background_layer& l, const std::string& url, const std::string&) override {
		LmCmd o{};
		o.kind = 3; o.text = url.c_str(); o.flags = int32_t(l.repeat);
		layer(o, l);
		set(o.widths, l.origin_box);
		out(o);
	}
	void draw_solid_fill(uint_ptr, const background_layer& l, const web_color& c) override {
		if (!c.alpha) return;
		LmCmd o{};
		o.color = rgba(c); o.flags = l.is_root;
		layer(o, l);
		out(o);
	}
	void gradient(const background_layer& l, const background_layer::gradient_base& g, float x0, float y0, float x1, float y1, int kind) {
		if (g.color_points.empty()) return;
		LmCmd o{};
		o.kind = 7; o.flags = kind;
		o.color = rgba(g.color_points.front().color); o.color2 = rgba(g.color_points.back().color);
		layer(o, l);
		o.widths[0] = x0; o.widths[1] = y0; o.widths[2] = x1; o.widths[3] = y1;
		out(o);
	}
	void draw_linear_gradient(uint_ptr, const background_layer& l, const background_layer::linear_gradient& g) override { gradient(l, g, g.start.x, g.start.y, g.end.x, g.end.y, 0); }
	void draw_radial_gradient(uint_ptr, const background_layer& l, const background_layer::radial_gradient& g) override { gradient(l, g, g.position.x, g.position.y, g.radius.x, g.radius.y, 1); }
	void draw_conic_gradient(uint_ptr, const background_layer& l, const background_layer::conic_gradient& g) override { gradient(l, g, g.position.x, g.position.y, g.radius, g.radius, 1); }
	void draw_borders(uint_ptr, const borders& b, const position& p, bool) override {
		LmCmd o{};
		o.kind = 1;
		set(o.box, p);
		corners(o.radius, b.radius);
		const border* side[4] = {&b.top, &b.right, &b.bottom, &b.left};
		bool any = false;
		for (int i = 0; i < 4; i++) {
			bool on = side[i]->style > border_style_hidden && side[i]->width > 0 && side[i]->color.alpha;
			o.widths[i] = on ? side[i]->width : 0;
			o.colors[i] = rgba(side[i]->color);
			any |= on;
		}
		o.flags = int32_t(b.top.width > 0 ? b.top.style : b.bottom.style);
		if (any) out(o);
	}
	void set_caption(const char*) override {}
	void set_base_url(const char*) override {}
	void link(const std::shared_ptr<document>&, const element::ptr&) override {}
	void on_anchor_click(const char* url, const element::ptr&) override { clicked = url ? url : ""; }
	void on_mouse_event(const element::ptr&, mouse_event) override {}
	void set_cursor(const char*) override {}
	void transform_text(string& t, text_transform tt) override {
		// Letters outside ASCII stay as they are.
		bool start = true;
		for (auto& c : t) {
			if (tt == text_transform_uppercase || (tt == text_transform_capitalize && start)) { if (c >= 'a' && c <= 'z') c -= 32; }
			else if (tt == text_transform_lowercase) { if (c >= 'A' && c <= 'Z') c += 32; }
			start = c == ' ';
		}
	}
	void import_css(string& text, const string&, string&) override { text.clear(); }
	void set_clip(const position& p, const border_radiuses& r) override {
		LmCmd o{};
		o.kind = 5;
		set(o.box, p);
		corners(o.radius, r);
		out(o);
	}
	void del_clip() override { LmCmd o{}; o.kind = 6; out(o); }
	void get_viewport(position& v) const override { v = position(0, 0, view, 800); }
	element::ptr create_element(const char*, const string_map&, const std::shared_ptr<document>&) override { return nullptr; }
	void get_media_features(media_features& m) const override {
		m.type = media_type_screen;
		m.width = view; m.height = 800;
		m.device_width = view; m.device_height = 800;
		m.color = 8; m.color_index = 256; m.monochrome = 0; m.resolution = 96;
	}
	void get_language(string& l, string& c) const override { l = "en"; c = ""; }
};

extern "C" {
Page* lm_open(const char* html, const char* sheet, const LmHost* host, float view) {
	Page* p = nullptr;
	try {
		p = new Page();
		p->host = *host;
		p->view = view;
		p->doc = document::createFromString(estring(html, encoding::utf_8), p, string(master_css) + sheet);
		if (p->doc) return p;
	} catch (...) {}
	delete p;
	return nullptr;
}
int32_t lm_layout(Page* p, float view, float* w, float* h) {
	try {
		p->view = view;
		p->doc->media_changed();
		p->doc->render(view);
		*w = p->doc->width();
		*h = p->doc->height();
		return 1;
	} catch (...) { return 0; }
}
int32_t lm_draw(Page* p) {
	try { p->doc->draw(1, 0, 0, nullptr); return 1; } catch (...) { return 0; }
}
// The link under a point, or null; valid until the next call.
const char* lm_link(Page* p, float x, float y) {
	try {
		p->clicked.clear();
		position::vector v;
		p->doc->on_mouse_over(x, y, x, y, v);
		p->doc->on_lbutton_down(x, y, x, y, v);
		p->doc->on_lbutton_up(x, y, x, y, v);
		p->doc->on_mouse_leave(v);
		return p->clicked.empty() ? nullptr : p->clicked.c_str();
	} catch (...) { return nullptr; }
}
void lm_close(Page* p) {
	if (!p) return;
	try { p->doc.reset(); } catch (...) {}
	delete p;
}
}
