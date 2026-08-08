//! Minimal `libEGL` ABI surface.
//!
//! Keeping these bindings local avoids pulling in a full EGL abstraction. The
//! declarations mirror the Khronos C ABI and intentionally expose only the
//! constants and functions required by `gpu.rs`.

#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::os::raw::{c_char, c_int, c_uint};

pub type EGLBoolean = c_uint;
pub type EGLint = c_int;
pub type EGLDisplay = *mut c_void;
pub type EGLConfig = *mut c_void;
pub type EGLSurface = *mut c_void;
pub type EGLContext = *mut c_void;
pub type EGLNativeDisplayType = *mut c_void;
pub type EGLNativeWindowType = *mut c_void;

// EGL boolean and attribute-list terminator values.
pub const FALSE: EGLBoolean = 0;
pub const TRUE: EGLBoolean = 1;
pub const NONE: EGLint = 0x3038;

// Configuration attributes used to request an RGBA-capable GLES2 window.
pub const SURFACE_TYPE: EGLint = 0x3033;
pub const WINDOW_BIT: EGLint = 0x0004;
pub const PBUFFER_BIT: EGLint = 0x0001;
pub const RENDERABLE_TYPE: EGLint = 0x3040;
pub const OPENGL_ES2_BIT: EGLint = 0x0004;
pub const RED_SIZE: EGLint = 0x3024;
pub const GREEN_SIZE: EGLint = 0x3023;
pub const BLUE_SIZE: EGLint = 0x3022;
pub const WIDTH: EGLint = 0x3057;
pub const HEIGHT: EGLint = 0x3056;
pub const CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
pub const OPENGL_ES_API: EGLint = 0x30A0;
pub const NO_CONTEXT: EGLContext = std::ptr::null_mut();
pub const NO_SURFACE: EGLSurface = std::ptr::null_mut();

// SAFETY CONTRACT:
// Callers must pass handles created by the same EGLDisplay, keep native
// Wayland objects alive for the lifetime of derived EGL surfaces, and invoke
// these functions from the rendering thread.
#[link(name = "EGL")]
extern "C" {
    pub fn eglGetDisplay(display_id: EGLNativeDisplayType) -> EGLDisplay;
    pub fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    pub fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean;
    pub fn eglBindAPI(api: EGLint) -> EGLBoolean;
    pub fn eglChooseConfig(
        dpy: EGLDisplay,
        attrib_list: *const EGLint,
        configs: *mut EGLConfig,
        config_size: EGLint,
        num_config: *mut EGLint,
    ) -> EGLBoolean;
    pub fn eglCreateContext(
        dpy: EGLDisplay,
        config: EGLConfig,
        share: EGLContext,
        attrib_list: *const EGLint,
    ) -> EGLContext;
    pub fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> EGLBoolean;
    pub fn eglCreateWindowSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        win: EGLNativeWindowType,
        attrib_list: *const EGLint,
    ) -> EGLSurface;
    pub fn eglCreatePbufferSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        attrib_list: *const EGLint,
    ) -> EGLSurface;
    pub fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    pub fn eglMakeCurrent(
        dpy: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        ctx: EGLContext,
    ) -> EGLBoolean;
    pub fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> EGLBoolean;
    pub fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    pub fn eglGetProcAddress(name: *const c_char) -> *const c_void;
}
