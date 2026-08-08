//! Wayland client and frame loop.
//!
//! Each output gets a non-interactive layer-shell background surface. The
//! compositor drives rendering through `wl_surface.frame` callbacks, so the
//! animation naturally follows each output's refresh cadence without polling.

mod egl;
mod gpu;

use std::time::{Duration, Instant};

use wayland_client::{
    protocol::{wl_callback, wl_compositor, wl_output, wl_region, wl_registry, wl_surface},
    Connection, Dispatch, Proxy, QueueHandle,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{self, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use crate::gpu::{Gpu, SurfGl};

const NS: &str = "waysaver";
/// ~15fps. The bundled shaders animate slowly enough that this is visually
/// indistinguishable from higher rates while proportionally cutting GPU work.
const FRAME_TIME: Duration = Duration::from_millis(66);

struct Surf {
    /// Output and protocol objects must outlive the EGL window built on them.
    output: wl_output::WlOutput,
    surface: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    gl: Option<SurfGl>,
    w: u32,
    h: u32,
    can_draw: bool,
    last_draw: Instant,
}

struct App {
    compositor: Option<wl_compositor::WlCompositor>,
    shell: Option<ZwlrLayerShellV1>,
    pending: Vec<wl_output::WlOutput>,
    surfs: Vec<Surf>,
    gpu: Gpu,
    start: Instant,
    exit: bool,
}

impl App {
    /// Create surfaces once all globals required by layer-shell are available.
    ///
    /// Registry globals may arrive in any order, so outputs are queued until
    /// both `wl_compositor` and `zwlr_layer_shell_v1` have been advertised.
    fn try_spawn(&mut self, qh: &QueueHandle<Self>) {
        if self.compositor.is_none() || self.shell.is_none() {
            return;
        }
        for output in std::mem::take(&mut self.pending) {
            self.add(qh, output);
        }
    }

    fn add(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.surfs.iter().any(|s| s.output == output) {
            return;
        }
        let comp = self.compositor.as_ref().unwrap();
        let surface = comp.create_surface(qh, ());

        // An empty input region makes the wallpaper transparent to pointer
        // input; clicks continue to the desktop or windows above it.
        let region = comp.create_region(qh, ());
        surface.set_input_region(Some(&region));
        // The shader always outputs alpha 1. Reuse the copied region to mark
        // the entire surface opaque so the compositor can skip blending.
        region.add(0, 0, i32::MAX, i32::MAX);
        surface.set_opaque_region(Some(&region));
        region.destroy();

        let layer = self.shell.as_ref().unwrap().get_layer_surface(
            &surface,
            Some(&output),
            zwlr_layer_shell_v1::Layer::Background,
            NS.to_string(),
            qh,
            (),
        );
        layer.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // A zero size anchored to all edges asks the compositor to choose the
        // full output dimensions.
        layer.set_size(0, 0);
        surface.commit();

        self.surfs.push(Surf {
            output,
            surface,
            layer,
            gl: None,
            w: 0,
            h: 0,
            can_draw: false,
            last_draw: Instant::now() - FRAME_TIME,
        });
    }

    fn maybe_draw(&mut self, qh: &QueueHandle<Self>, i: usize) {
        if i >= self.surfs.len() {
            return;
        }
        let t = self.start.elapsed().as_secs_f32();
        let s = &mut self.surfs[i];
        if !s.can_draw || s.w == 0 || s.h == 0 {
            return;
        }
        s.can_draw = false;

        let (w, h) = (s.w, s.h);
        if s.gl.is_none() {
            // EGL creation is deferred until layer-shell supplies a real size.
            s.gl = Some(self.gpu.create_surface(s.surface.id(), w as i32, h as i32));
        }

        // Request exactly one callback before presenting. EGL swap commits the
        // surface, and the next callback grants permission for another frame.
        s.surface.frame(qh, i);
        let gl = s.gl.as_ref().unwrap();
        self.gpu.draw(gl, w, h, t);
        s.last_draw = Instant::now();
    }
}

macro_rules! noop_dispatch {
    // These interfaces have no events that affect this client. wayland-client
    // still requires a Dispatch implementation for every bound object type.
    ($($ty:ty),+ $(,)?) => {$(
        impl Dispatch<$ty, ()> for App {
            fn event(
                _: &mut Self,
                _: &$ty,
                _: <$ty as wayland_client::Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )+};
}

noop_dispatch!(
    wl_compositor::WlCompositor,
    wl_region::WlRegion,
    wl_surface::WlSurface,
    wl_output::WlOutput,
    ZwlrLayerShellV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(
        app: &mut Self,
        reg: &wl_registry::WlRegistry,
        ev: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match ev {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" => app.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_output" => {
                    app.pending.push(reg.bind(name, version.min(4), qh, ()));
                    app.try_spawn(qh);
                }
                "zwlr_layer_shell_v1" => {
                    app.shell = Some(reg.bind(name, version.min(4), qh, ()));
                    app.try_spawn(qh);
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                // EGL windows wrap wl_surface objects and must be destroyed
                // before their underlying Wayland output/surface disappears.
                let doomed: Vec<usize> = app
                    .surfs
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.output.id().protocol_id() == name)
                    .map(|(i, _)| i)
                    .collect();
                for i in doomed.into_iter().rev() {
                    let mut s = app.surfs.remove(i);
                    if let Some(gl) = s.gl.take() {
                        app.gpu.destroy_surface(gl);
                    }
                }
                app.pending.retain(|o| o.id().protocol_id() != name);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for App {
    fn event(
        app: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        ev: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match ev {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if let Some(i) = app.surfs.iter().position(|s| &s.layer == layer) {
                    if width > 0 && height > 0 {
                        let (ow, oh) = (app.surfs[i].w, app.surfs[i].h);
                        app.surfs[i].w = width;
                        app.surfs[i].h = height;
                        if let Some(gl) = app.surfs[i].gl.as_ref() {
                            if (ow, oh) != (width, height) {
                                app.gpu.resize(gl, width as i32, height as i32);
                            }
                        }
                    }
                    app.surfs[i].can_draw = true;
                    // The first configure starts the same callback-driven loop
                    // used by every subsequent frame.
                    app.maybe_draw(qh, i);
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(i) = app.surfs.iter().position(|s| &s.layer == layer) {
                    let mut s = app.surfs.remove(i);
                    if let Some(gl) = s.gl.take() {
                        app.gpu.destroy_surface(gl);
                    }
                }
                app.exit |= app.surfs.is_empty();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, usize> for App {
    fn event(
        app: &mut Self,
        _: &wl_callback::WlCallback,
        ev: wl_callback::Event,
        &i: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = ev {
            if i >= app.surfs.len() {
                return;
            }

            // The callback arrives at the next compositor refresh. Sleep only
            // for the remainder, then present; no polling or intermediate
            // callbacks are needed while this non-interactive client waits.
            let remaining = FRAME_TIME.saturating_sub(app.surfs[i].last_draw.elapsed());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }

            app.surfs[i].can_draw = true;
            app.maybe_draw(qh, i);
        }
    }
}

fn main() {
    let path = match std::env::args().nth(1) {
        Some(arg) if arg == "-h" || arg == "--help" => {
            println!("Usage: waysaver <shader.shd>");
            return;
        }
        Some(path) => path,
        None => {
            eprintln!("Usage: waysaver <shader.shd>");
            std::process::exit(2);
        }
    };
    let shader = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        eprintln!("waysaver: cannot read {path:?}: {error}");
        std::process::exit(1);
    });

    let conn = Connection::connect_to_env().expect("WAYLAND_DISPLAY");
    let display_ptr = conn.display().id().as_ptr() as *mut _;

    let mut q = conn.new_event_queue::<App>();
    let qh = q.handle();
    let _registry = conn.display().get_registry(&qh, ());

    let mut app = App {
        compositor: None,
        shell: None,
        pending: Vec::new(),
        surfs: Vec::new(),
        gpu: Gpu::new(display_ptr, &shader),
        start: Instant::now(),
        exit: false,
    };

    q.roundtrip(&mut app).expect("globals");
    if app.shell.is_none() {
        eprintln!("waysaver: need zwlr_layer_shell_v1");
        std::process::exit(1);
    }
    app.try_spawn(&qh);

    while !app.exit {
        q.blocking_dispatch(&mut app).expect("dispatch");
    }
}
