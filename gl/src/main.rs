//! Draws dots with the graphics card. A Lite program is one static file, which cannot open a
//! driver; it starts this one with a socket as descriptor 3 and tells it what to draw
//! (`lib.rs`). A driver that fails or crashes ends this process only: the other goes on with
//! the processor.
//!
//! OpenGL ES 2 on a render node, without a window: any card of the last fifteen years.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};

use lite_gl::*;

type Ptr = *mut c_void;

/// The functions of a library, by name.
struct Library(Ptr);

impl Library {
    fn open(names: &[&str]) -> Result<Library, String> {
        for n in names {
            let c = CString::new(*n).unwrap_or_default();
            // SAFETY: a system library, opened once and never closed.
            let p = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if !p.is_null() {
                return Ok(Library(p));
            }
        }
        Err(format!("{} not found", names[0]))
    }

    fn get(&self, name: &str) -> Ptr {
        let c = CString::new(name).unwrap_or_default();
        // SAFETY: the library is open.
        unsafe { libc::dlsym(self.0, c.as_ptr()) }
    }
}

macro_rules! functions {
    ($what:ident { $($f:ident($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $what { $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)* }
        impl $what {
            fn load(get: impl Fn(&str) -> Ptr) -> Result<$what, String> {
                Ok($what { $($f: {
                    let p = get(stringify!($f));
                    if p.is_null() { return Err(concat!(stringify!($f), " is missing").into()); }
                    // SAFETY: the C declaration of this name.
                    unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($a),*) $(-> $r)?>(p) }
                },)* })
            }
        }
    };
}

functions!(Gbm {
    gbm_create_device(c_int) -> Ptr;
    gbm_bo_create(Ptr, u32, u32, u32, u32) -> Ptr;
    gbm_bo_create_with_modifiers(Ptr, u32, u32, u32, *const u64, c_uint) -> Ptr;
    gbm_bo_get_modifier(Ptr) -> u64;
    gbm_bo_get_plane_count(Ptr) -> c_int;
    gbm_bo_get_offset(Ptr, c_int) -> u32;
    gbm_bo_get_stride_for_plane(Ptr, c_int) -> u32;
    gbm_bo_get_fd(Ptr) -> c_int;
    gbm_bo_destroy(Ptr);
});

functions!(Egl {
    eglGetProcAddress(*const c_char) -> Ptr;
    eglInitialize(Ptr, *mut c_int, *mut c_int) -> c_uint;
    eglQueryString(Ptr, c_int) -> *const c_char;
    eglBindAPI(c_uint) -> c_uint;
    eglChooseConfig(Ptr, *const c_int, *mut Ptr, c_int, *mut c_int) -> c_uint;
    eglCreateContext(Ptr, Ptr, Ptr, *const c_int) -> Ptr;
    eglMakeCurrent(Ptr, Ptr, Ptr, Ptr) -> c_uint;
});

functions!(More {
    eglGetPlatformDisplayEXT(c_uint, Ptr, *const c_int) -> Ptr;
    eglCreateImageKHR(Ptr, Ptr, c_uint, Ptr, *const c_int) -> Ptr;
    eglDestroyImageKHR(Ptr, Ptr) -> c_uint;
    glEGLImageTargetRenderbufferStorageOES(c_uint, Ptr);
});

functions!(Gl {
    glGetString(c_uint) -> *const c_char;
    glGetFloatv(c_uint, *mut f32);
    glCreateShader(c_uint) -> c_uint;
    glShaderSource(c_uint, c_int, *const *const c_char, *const c_int);
    glCompileShader(c_uint);
    glGetShaderiv(c_uint, c_uint, *mut c_int);
    glCreateProgram() -> c_uint;
    glAttachShader(c_uint, c_uint);
    glBindAttribLocation(c_uint, c_uint, *const c_char);
    glLinkProgram(c_uint);
    glGetProgramiv(c_uint, c_uint, *mut c_int);
    glUseProgram(c_uint);
    glGetUniformLocation(c_uint, *const c_char) -> c_int;
    glUniform2f(c_int, f32, f32);
    glUniform4f(c_int, f32, f32, f32, f32);
    glUniform1f(c_int, f32);
    glVertexAttribPointer(c_uint, c_int, c_uint, u8, c_int, *const c_void);
    glEnableVertexAttribArray(c_uint);
    glGenFramebuffers(c_int, *mut c_uint);
    glDeleteFramebuffers(c_int, *const c_uint);
    glBindFramebuffer(c_uint, c_uint);
    glFramebufferRenderbuffer(c_uint, c_uint, c_uint, c_uint);
    glCheckFramebufferStatus(c_uint) -> c_uint;
    glGenRenderbuffers(c_int, *mut c_uint);
    glDeleteRenderbuffers(c_int, *const c_uint);
    glBindRenderbuffer(c_uint, c_uint);
    glViewport(c_int, c_int, c_int, c_int);
    glClearColor(f32, f32, f32, f32);
    glClear(c_uint);
    glEnable(c_uint);
    glBlendFunc(c_uint, c_uint);
    glDrawArrays(c_uint, c_int, c_int);
    glFinish();
    glGetError() -> c_uint;
});

const FRAMEBUFFER: c_uint = 0x8D40;
const RENDERBUFFER: c_uint = 0x8D41;

const VERTEX: &str = "
attribute vec3 dot; attribute vec4 color;
uniform vec2 size;
varying vec4 ink; varying vec2 body;
void main() {
    gl_Position = vec4(dot.xy / size * 2.0 - 1.0, 0.0, 1.0);
    float wide = 2.0 * ceil(dot.z + 1.0);
    gl_PointSize = wide;
    body = vec2(wide, dot.z + 0.5);
    ink = color;
}";

const FRAGMENT: &str = "
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform vec4 card; uniform float corner;
varying vec4 ink; varying vec2 body;
void main() {
    float a = clamp(body.y - length(gl_PointCoord - 0.5) * body.x, 0.0, 1.0) * ink.a;
    if (card.z > 0.0) {
        vec2 d = abs(gl_FragCoord.xy - card.xy - card.zw * 0.5) - card.zw * 0.5 + corner;
        a *= clamp(0.5 - (length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - corner), 0.0, 1.0);
    }
    gl_FragColor = vec4(ink.rgb * a, a);
}";

struct Buffer {
    bo: Ptr,
    image: Ptr,
    render: c_uint,
    frame: c_uint,
}

struct Card {
    gbm: Gbm,
    device: Ptr,
    display: Ptr,
    more: More,
    gl: Gl,
    size_at: c_int,
    card_at: c_int,
    corner_at: c_int,
    buffers: Vec<Buffer>,
    size: (u32, u32),
}

/// The milliseconds of processor this program took so far, its threads too.
fn processor() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: it writes one timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &raw mut t) };
    t.tv_sec as f64 * 1000.0 + t.tv_nsec as f64 / 1e6
}

/// The render node of a device number (the compositor's own card), or the first there is.
fn node(device: u64) -> Result<c_int, String> {
    let real = |n: u64| std::fs::canonicalize(format!("/sys/dev/char/{}:{}/device", libc::major(n), libc::minor(n))).ok();
    let wanted = (device != 0).then(|| real(device)).flatten();
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri").map_err(|e| format!("/dev/dri: {e}"))?.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains("renderD")).collect();
    nodes.sort();
    let same = |p: &std::path::Path| {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(p).is_ok_and(|m| real(m.rdev()) == wanted)
    };
    let p = if wanted.is_some() { nodes.iter().find(|p| same(p)) } else { nodes.first() }.ok_or("no card to draw with")?;
    let c = CString::new(p.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: a plain open.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
    if fd < 0 { Err(format!("{}: {}", p.display(), std::io::Error::last_os_error())) } else { Ok(fd) }
}

impl Card {
    fn open(device: u64) -> Result<Card, String> {
        let gbm = Library::open(&["libgbm.so.1"])?;
        let egl_lib = Library::open(&["libEGL.so.1"])?;
        let gles = Library::open(&["libGLESv2.so.2"])?;
        let gbm = Gbm::load(|n| gbm.get(n))?;
        let egl = Egl::load(|n| egl_lib.get(n))?;
        let fd = node(device)?;
        // SAFETY: the calls of EGL and GL in their documented order, on objects made here.
        unsafe {
            let more = More::load(|n| CString::new(n).map_or(std::ptr::null_mut(), |c| (egl.eglGetProcAddress)(c.as_ptr())))?;
            let device = (gbm.gbm_create_device)(fd);
            if device.is_null() {
                return Err("the card has no buffers to share".into());
            }
            let none = [0x3038];
            // EGL_PLATFORM_GBM_KHR
            let display = (more.eglGetPlatformDisplayEXT)(0x31D7, device, none.as_ptr());
            let (mut a, mut b) = (0, 0);
            if display.is_null() || (egl.eglInitialize)(display, &raw mut a, &raw mut b) == 0 {
                return Err("EGL does not start".into());
            }
            let has = (egl.eglQueryString)(display, 0x3055);
            let has = if has.is_null() { String::new() } else { CStr::from_ptr(has).to_string_lossy().into_owned() };
            for e in ["EGL_KHR_surfaceless_context", "EGL_EXT_image_dma_buf_import"] {
                if !has.split(' ').any(|x| x == e) {
                    return Err(format!("no {e}"));
                }
            }
            (egl.eglBindAPI)(0x30A0);
            let mut config = std::ptr::null_mut();
            if !has.split(' ').any(|x| x == "EGL_KHR_no_config_context") {
                let mut n = 0;
                (egl.eglChooseConfig)(display, [0x3040, 4, 0x3038].as_ptr(), &raw mut config, 1, &raw mut n);
            }
            let context = (egl.eglCreateContext)(display, config, std::ptr::null_mut(), [0x3098, 2, 0x3038].as_ptr());
            if context.is_null() || (egl.eglMakeCurrent)(display, std::ptr::null_mut(), std::ptr::null_mut(), context) == 0 {
                return Err("no OpenGL ES 2".into());
            }
            let gl = Gl::load(|n| gles.get(n))?;
            let name = (gl.glGetString)(0x1F01);
            let name = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
            // The processor playing a card is slower than the program itself.
            if ["llvmpipe", "softpipe", "swrast", "software"].iter().any(|s| name.to_lowercase().contains(s)) {
                return Err(format!("{name}: no card"));
            }
            let mut sizes = [0.0f32; 2];
            (gl.glGetFloatv)(0x846D, sizes.as_mut_ptr());
            if sizes[1] < 63.0 {
                return Err(format!("{name}: points of {} pixels at most", sizes[1]));
            }
            eprintln!("lite-gl: {name}");
            let shader = |kind, text: &str| {
                let s = (gl.glCreateShader)(kind);
                let (p, n) = (text.as_ptr().cast(), text.len() as c_int);
                (gl.glShaderSource)(s, 1, &raw const p, &raw const n);
                (gl.glCompileShader)(s);
                let mut ok = 0;
                (gl.glGetShaderiv)(s, 0x8B81, &raw mut ok);
                if ok == 0 { Err("a shader does not compile".to_string()) } else { Ok(s) }
            };
            let p = (gl.glCreateProgram)();
            (gl.glAttachShader)(p, shader(0x8B31, VERTEX)?);
            (gl.glAttachShader)(p, shader(0x8B30, FRAGMENT)?);
            (gl.glBindAttribLocation)(p, 0, c"dot".as_ptr());
            (gl.glBindAttribLocation)(p, 1, c"color".as_ptr());
            (gl.glLinkProgram)(p);
            let mut ok = 0;
            (gl.glGetProgramiv)(p, 0x8B82, &raw mut ok);
            if ok == 0 {
                return Err("the shaders do not link".into());
            }
            (gl.glUseProgram)(p);
            (gl.glEnableVertexAttribArray)(0);
            (gl.glEnableVertexAttribArray)(1);
            (gl.glEnable)(0x0BE2);
            (gl.glBlendFunc)(1, 0x0303);
            (gl.glClearColor)(0.0, 0.0, 0.0, 0.0);
            let at = |n: &CStr| (gl.glGetUniformLocation)(p, n.as_ptr());
            let (size_at, card_at, corner_at) = (at(c"size"), at(c"card"), at(c"corner"));
            Ok(Card { gbm, device, display, more, gl, size_at, card_at, corner_at, buffers: Vec::new(), size: (0, 0) })
        }
    }

    /// New buffers of a size, laid out as the compositor can read them; tells each.
    fn resize(&mut self, socket: c_int, size: (u32, u32), modifiers: &[u64]) -> Result<(), String> {
        let (w, h) = size;
        // SAFETY: as above; what is deleted was made here and is not used after.
        unsafe {
            for b in self.buffers.drain(..) {
                (self.gl.glDeleteFramebuffers)(1, &raw const b.frame);
                (self.gl.glDeleteRenderbuffers)(1, &raw const b.render);
                (self.more.eglDestroyImageKHR)(self.display, b.image);
                (self.gbm.gbm_bo_destroy)(b.bo);
            }
            let named: Vec<u64> = modifiers.iter().copied().filter(|m| *m != INVALID).collect();
            let plain = named.len() < modifiers.len() || modifiers.is_empty();
            for i in 0..BUFFERS {
                let mut bo = std::ptr::null_mut();
                let mut said = false;
                if !named.is_empty() {
                    bo = (self.gbm.gbm_bo_create_with_modifiers)(self.device, w, h, ARGB8888, named.as_ptr(), named.len() as _);
                    // More planes than one hold what only the same card reads: plain ones then.
                    if !bo.is_null() && (self.gbm.gbm_bo_get_plane_count)(bo) != 1 {
                        (self.gbm.gbm_bo_destroy)(bo);
                        bo = std::ptr::null_mut();
                        if named.contains(&LINEAR) {
                            bo = (self.gbm.gbm_bo_create_with_modifiers)(self.device, w, h, ARGB8888, [LINEAR].as_ptr(), 1);
                        }
                    }
                    said = !bo.is_null();
                }
                if bo.is_null() && plain {
                    bo = (self.gbm.gbm_bo_create)(self.device, w, h, ARGB8888, 4);
                }
                if bo.is_null() && named.contains(&LINEAR) {
                    // GBM_BO_USE_RENDERING | GBM_BO_USE_LINEAR
                    bo = (self.gbm.gbm_bo_create)(self.device, w, h, ARGB8888, 4 | 16);
                    said = !bo.is_null();
                }
                if bo.is_null() {
                    return Err("no buffer that the compositor can read".into());
                }
                let modifier = if said { (self.gbm.gbm_bo_get_modifier)(bo) } else { INVALID };
                let fd = (self.gbm.gbm_bo_get_fd)(bo);
                let (offset, stride) = ((self.gbm.gbm_bo_get_offset)(bo, 0), (self.gbm.gbm_bo_get_stride_for_plane)(bo, 0));
                let mut about = vec![0x3057, w as c_int, 0x3056, h as c_int, 0x3271, ARGB8888 as c_int, 0x3272, fd, 0x3273, offset as c_int, 0x3274, stride as c_int];
                if modifier != INVALID {
                    let [high, low] = halves(modifier);
                    about.extend([0x3443, low as c_int, 0x3444, high as c_int]);
                }
                about.push(0x3038);
                let image = (self.more.eglCreateImageKHR)(self.display, std::ptr::null_mut(), 0x3270, std::ptr::null_mut(), about.as_ptr());
                if fd < 0 || image.is_null() {
                    return Err("the buffer cannot be shared".into());
                }
                let (mut render, mut frame) = (0, 0);
                (self.gl.glGenRenderbuffers)(1, &raw mut render);
                (self.gl.glBindRenderbuffer)(RENDERBUFFER, render);
                (self.more.glEGLImageTargetRenderbufferStorageOES)(RENDERBUFFER, image);
                (self.gl.glGenFramebuffers)(1, &raw mut frame);
                (self.gl.glBindFramebuffer)(FRAMEBUFFER, frame);
                (self.gl.glFramebufferRenderbuffer)(FRAMEBUFFER, 0x8CE0, RENDERBUFFER, render);
                if (self.gl.glCheckFramebufferStatus)(FRAMEBUFFER) != 0x8CD5 {
                    return Err("the card does not draw on a shared buffer".into());
                }
                let [high, low] = halves(modifier);
                let ok = send(socket, &[READY, i as u32, 1, high, low, offset, stride], &[fd]);
                libc::close(fd);
                if !ok {
                    return Err("nobody listens".into());
                }
                self.buffers.push(Buffer { bo, image, render, frame });
            }
            (self.gl.glViewport)(0, 0, w as _, h as _);
            (self.gl.glUniform2f)(self.size_at, w as f32, h as f32);
        }
        self.size = size;
        Ok(())
    }

    /// Whether it is worth it: an old card, or a driver that does half of the work with the
    /// processor, is slower than the program itself.
    fn tries(&self) -> Result<(), String> {
        let mut m = vec![0u8; MEMORY];
        let n = 6000;
        let cut = Cut { area: [0.0; 5], count: n as u32 };
        // SAFETY: both are inside of `m`.
        unsafe {
            m.as_mut_ptr().cast::<Cut>().write_unaligned(cut);
            for i in 0..n {
                let d = Dot { x: (i * 37 % self.size.0 as usize) as f32, y: (i * 101 % self.size.1 as usize) as f32, r: 2.0, color: [255, 255, 255, 40] };
                m.as_mut_ptr().add(DOTS_AT).cast::<Dot>().add(i).write_unaligned(d);
            }
        }
        // The first ones wake the card and compile what it needs.
        let mut best = (f64::MAX, f64::MAX);
        for i in 0..6 {
            let (t, busy) = (std::time::Instant::now(), processor());
            self.draw(i % BUFFERS, &m, 1)?;
            best = (best.0.min(t.elapsed().as_secs_f64() * 1000.0), best.1.min(processor() - busy));
        }
        eprintln!("lite-gl: {n} dots in {:.1} ms, {:.1} of the processor", best.0, best.1);
        if best.0 > 14.0 || best.1 > 5.0 { Err("too slow".into()) } else { Ok(()) }
    }

    /// Draws the dots that are in the shared memory.
    fn draw(&self, buffer: usize, memory: &[u8], cuts: usize) -> Result<(), String> {
        let b = self.buffers.get(buffer).ok_or("no such buffer")?;
        // SAFETY: the memory is `MEMORY` long and the counts are kept inside of it.
        unsafe {
            (self.gl.glBindFramebuffer)(FRAMEBUFFER, b.frame);
            (self.gl.glClear)(0x4000);
            let dots = memory.as_ptr().add(DOTS_AT);
            let step = std::mem::size_of::<Dot>() as c_int;
            (self.gl.glVertexAttribPointer)(0, 3, 0x1406, 0, step, dots.cast());
            (self.gl.glVertexAttribPointer)(1, 4, 0x1401, 1, step, dots.add(12).cast());
            let mut from = 0;
            for i in 0..cuts.min(CUTS) {
                let c = memory.as_ptr().cast::<Cut>().add(i).read_unaligned();
                let many = (c.count as usize).min(DOTS - from);
                let [x, y, w, h, r] = c.area;
                (self.gl.glUniform4f)(self.card_at, x, y, w, h);
                (self.gl.glUniform1f)(self.corner_at, r);
                (self.gl.glDrawArrays)(0, from as c_int, many as c_int);
                from += many;
            }
            // Not every driver tells the compositor to wait: it gets finished pictures.
            (self.gl.glFinish)();
            match (self.gl.glGetError)() {
                0 => Ok(()),
                e => Err(format!("error {e:#x}")),
            }
        }
    }
}

fn serve(socket: c_int) -> Result<(), String> {
    let mut card: Option<Card> = None;
    let mut memory: &[u8] = &[];
    let mut tried = false;
    while let Some((m, fds)) = receive(socket, -1) {
        match m[..] {
            [SIZE, w, h, high, low, n, ref list @ ..] if list.len() == n as usize * 2 => {
                if let Some(fd) = fds.first() {
                    // SAFETY: memory the other side made of this size; numbers only are read.
                    let p = unsafe { libc::mmap(std::ptr::null_mut(), MEMORY, libc::PROT_READ, libc::MAP_SHARED, *fd, 0) };
                    if p == libc::MAP_FAILED {
                        return Err("no shared memory".into());
                    }
                    // SAFETY: mapped until the end of the process.
                    memory = unsafe { std::slice::from_raw_parts(p.cast(), MEMORY) };
                }
                if card.is_none() {
                    card = Some(Card::open(whole(high, low))?);
                }
                let modifiers: Vec<u64> = list.as_chunks().0.iter().map(|&[high, low]| whole(high, low)).collect();
                let card = card.as_mut().unwrap();
                card.resize(socket, (w, h), &modifiers)?;
                if !tried {
                    card.tries()?;
                    tried = true;
                }
            }
            [DRAW, buffer, cuts] if !memory.is_empty() => {
                card.as_ref().ok_or("no size yet")?.draw(buffer as usize, memory, cuts as usize)?;
                if !send(socket, &[DONE, buffer], &[]) {
                    break;
                }
            }
            _ => return Err("a message that makes no sense".into()),
        }
        for fd in fds {
            // SAFETY: received here, used up above.
            unsafe { libc::close(fd) };
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = serve(3) {
        eprintln!("lite-gl: {e}");
        send(3, &[NO], &[]);
        std::process::exit(1);
    }
}
