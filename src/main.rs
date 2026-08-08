mod egl;
mod gpu;

use std::time::Instant;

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

struct Surf {
    output: wl_output::WlOutput,
    surface: wl_surface::WlSurface,
    layer: ZwlrLayerSurfaceV1,
    gl: Option<SurfGl>,
    w: u32,
    h: u32,
    can_draw: bool,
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
        let region = comp.create_region(qh, ());
        surface.set_input_region(Some(&region));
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
            s.gl = Some(self.gpu.create_surface(s.surface.id(), w as i32, h as i32));
        }

        // Frame callback before swap (swap commits the surface).
        s.surface.frame(qh, i);
        let gl = s.gl.as_ref().unwrap();
        self.gpu.draw(gl, w, h, t);
    }
}

macro_rules! noop_dispatch {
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
                // Drop GL resources before the protocol objects go away.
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
        if matches!(ev, wl_callback::Event::Done { .. }) && i < app.surfs.len() {
            app.surfs[i].can_draw = true;
            app.maybe_draw(qh, i);
        }
    }
}

fn main() {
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
        gpu: Gpu::new(display_ptr),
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
