//! Minimal EGL + OpenGL ES 2 renderer.
//!
//! A single oversized triangle covers the viewport. The fragment shader
//! computes every pixel from normalized coordinates and elapsed time, avoiding
//! textures, per-shape geometry, and CPU-side framebuffer work.

use std::ffi::{c_void, CString};

use glow::HasContext;
use wayland_client::backend::ObjectId;
use wayland_egl::WlEglSurface;

use crate::egl;

const VS: &str = r#"#version 100
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

pub struct Gpu {
    display: egl::EGLDisplay,
    context: egl::EGLContext,
    config: egl::EGLConfig,
    gl: glow::Context,
    _program: glow::Program,
    u_time: Option<glow::UniformLocation>,
    u_resolution: Option<glow::UniformLocation>,
    // Cached state avoids repeating relatively expensive EGL/GL state changes
    // on every frame when rendering a single output.
    current: egl::EGLSurface,
    size: (u32, u32),
}

pub struct SurfGl {
    window: WlEglSurface,
    surface: egl::EGLSurface,
}

impl Gpu {
    pub fn new(wl_display: *mut c_void, fragment_shader: &str) -> Self {
        // SAFETY: `wl_display` is the live display pointer owned by the
        // wayland-client Connection. All EGL calls remain on this thread and
        // the connection outlives Gpu.
        unsafe {
            let display = egl::eglGetDisplay(wl_display);
            assert!(!display.is_null(), "eglGetDisplay");
            let mut major = 0;
            let mut minor = 0;
            assert_eq!(
                egl::eglInitialize(display, &mut major, &mut minor),
                egl::TRUE,
                "eglInitialize"
            );
            assert_eq!(egl::eglBindAPI(egl::OPENGL_ES_API), egl::TRUE);

            let attribs = [
                egl::SURFACE_TYPE,
                egl::WINDOW_BIT | egl::PBUFFER_BIT,
                egl::RENDERABLE_TYPE,
                egl::OPENGL_ES2_BIT,
                egl::RED_SIZE,
                8,
                egl::GREEN_SIZE,
                8,
                egl::BLUE_SIZE,
                8,
                egl::NONE,
            ];
            let mut config: egl::EGLConfig = std::ptr::null_mut();
            let mut n = 0;
            assert_eq!(
                egl::eglChooseConfig(display, attribs.as_ptr(), &mut config, 1, &mut n),
                egl::TRUE
            );
            assert!(n > 0 && !config.is_null(), "no EGL config");

            let ctx_attribs = [egl::CONTEXT_CLIENT_VERSION, 2, egl::NONE];
            let context =
                egl::eglCreateContext(display, config, egl::NO_CONTEXT, ctx_attribs.as_ptr());
            assert!(!context.is_null(), "eglCreateContext");

            let pbuf_attribs = [egl::WIDTH, 1, egl::HEIGHT, 1, egl::NONE];
            let pbuf = egl::eglCreatePbufferSurface(display, config, pbuf_attribs.as_ptr());
            assert!(!pbuf.is_null(), "pbuffer");
            assert_eq!(egl::eglMakeCurrent(display, pbuf, pbuf, context), egl::TRUE);
            // Wayland frame callbacks are the sole frame clock. Disabling
            // EGL's swap interval avoids applying a second, driver-level wait.
            assert_eq!(egl::eglSwapInterval(display, 0), egl::TRUE);

            // EGL resolves GLES entry points for the active driver. `glow`
            // stores those function pointers for the lifetime of this context.
            let gl = glow::Context::from_loader_function(|name| {
                let Ok(c) = CString::new(name) else {
                    return std::ptr::null();
                };
                egl::eglGetProcAddress(c.as_ptr())
            });

            let program = build_program(&gl, fragment_shader);
            let u_time = gl.get_uniform_location(program, "u_time");
            let u_resolution = gl.get_uniform_location(program, "u_resolution");

            // One oversized triangle covers the full clip-space viewport
            // without a diagonal seam or a second draw call.
            let verts: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            let vbo = gl.create_buffer().expect("vbo");
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                std::slice::from_raw_parts(verts.as_ptr().cast(), std::mem::size_of_val(&verts)),
                glow::STATIC_DRAW,
            );
            let loc = gl.get_attrib_location(program, "a_pos").expect("a_pos") as u32;
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 0, 0);
            gl.use_program(Some(program));

            egl::eglMakeCurrent(display, egl::NO_SURFACE, egl::NO_SURFACE, egl::NO_CONTEXT);
            egl::eglDestroySurface(display, pbuf);

            Self {
                display,
                context,
                config,
                gl,
                _program: program,
                u_time,
                u_resolution,
                current: egl::NO_SURFACE,
                size: (0, 0),
            }
        }
    }

    pub fn create_surface(&self, wl_surface_id: ObjectId, w: i32, h: i32) -> SurfGl {
        // WlEglSurface adapts a wl_surface into the native window type expected
        // by EGL. It must be dropped before that wl_surface is destroyed.
        let window = WlEglSurface::new(wl_surface_id, w, h).expect("wl_egl_window");
        let surface = unsafe {
            egl::eglCreateWindowSurface(
                self.display,
                self.config,
                window.ptr() as egl::EGLNativeWindowType,
                std::ptr::null(),
            )
        };
        assert!(!surface.is_null(), "eglCreateWindowSurface");
        SurfGl { window, surface }
    }

    pub fn resize(&self, surf: &SurfGl, w: i32, h: i32) {
        surf.window.resize(w, h, 0, 0);
    }

    pub fn draw(&mut self, surf: &SurfGl, w: u32, h: u32, time: f32) {
        // SAFETY: the context, program, and target surface were all created
        // from this EGL display and remain alive for the duration of the call.
        unsafe {
            let gl = &self.gl;
            if self.current != surf.surface {
                // Context switches only occur when moving between outputs.
                assert_eq!(
                    egl::eglMakeCurrent(self.display, surf.surface, surf.surface, self.context),
                    egl::TRUE
                );
                self.current = surf.surface;
                self.size = (0, 0);
            }
            if self.size != (w, h) {
                // Resolution changes only on initial configure or output resize.
                gl.viewport(0, 0, w as i32, h as i32);
                gl.uniform_2_f32(self.u_resolution.as_ref(), w as f32, h as f32);
                self.size = (w, h);
            }
            gl.uniform_1_f32(self.u_time.as_ref(), time);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            assert_eq!(
                egl::eglSwapBuffers(self.display, surf.surface),
                egl::TRUE,
                "swap"
            );
        }
    }

    pub fn destroy_surface(&mut self, surf: SurfGl) {
        unsafe {
            if self.current == surf.surface {
                egl::eglMakeCurrent(
                    self.display,
                    egl::NO_SURFACE,
                    egl::NO_SURFACE,
                    egl::NO_CONTEXT,
                );
                self.current = egl::NO_SURFACE;
            }
            egl::eglDestroySurface(self.display, surf.surface);
        }
        drop(surf.window);
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // Release the current binding before destroying the context/display.
        unsafe {
            egl::eglMakeCurrent(
                self.display,
                egl::NO_SURFACE,
                egl::NO_SURFACE,
                egl::NO_CONTEXT,
            );
            egl::eglDestroyContext(self.display, self.context);
            egl::eglTerminate(self.display);
        }
    }
}

unsafe fn build_program(gl: &glow::Context, fragment_shader: &str) -> glow::Program {
    // Shader objects are no longer needed after a successful program link.
    let vs = compile(gl, glow::VERTEX_SHADER, VS);
    let fs = compile(gl, glow::FRAGMENT_SHADER, fragment_shader);
    let prog = gl.create_program().expect("program");
    gl.attach_shader(prog, vs);
    gl.attach_shader(prog, fs);
    gl.link_program(prog);
    if !gl.get_program_link_status(prog) {
        panic!("link: {}", gl.get_program_info_log(prog));
    }
    gl.delete_shader(vs);
    gl.delete_shader(fs);
    prog
}

unsafe fn compile(gl: &glow::Context, kind: u32, src: &str) -> glow::Shader {
    let sh = gl.create_shader(kind).expect("shader");
    gl.shader_source(sh, src);
    gl.compile_shader(sh);
    if !gl.get_shader_compile_status(sh) {
        panic!("compile: {}", gl.get_shader_info_log(sh));
    }
    sh
}
