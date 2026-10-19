//! #196 step 1: a layer surface (top layer, anchored top/left/right, 0x32, exclusive
//! zone 32) on its own Wayland connection (I1), with a wgpu surface made from the raw
//! handles. It clears to a colour and reports what it saw. Throwaway.
//!
//! `SPIKE_SECS` (default 15) is how long it stays up. Run it, then maximise a window
//! to see whether the bar's zone is respected.

use std::ffi::c_void;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::ptr::NonNull;
use std::time::{Duration, Instant};

use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_surface},
};

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

struct Spike {
    registry: RegistryState,
    outputs: OutputState,
    layer: LayerSurface,
    conn: Connection,
    gpu: Option<Gpu>,
    configures: Vec<(u32, u32)>,
    frames: u32,
    closed: bool,
}

impl Spike {
    fn create_gpu(&mut self, width: u32, height: u32) {
        let display = NonNull::new(self.conn.backend().display_ptr() as *mut c_void).unwrap();
        let surface_ptr = NonNull::new(self.layer.wl_surface().id().as_ptr() as *mut c_void).unwrap();
        let instance = wgpu::Instance::default();
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display))),
                raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(surface_ptr)),
            })
        }
        .expect("create_surface_unsafe");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .expect("adapter");
        let info = adapter.get_info();
        println!("adapter: {} ({:?}, {:?})", info.name, info.device_type, info.backend);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("device");
        let caps = surface.get_capabilities(&adapter);
        println!("surface formats: {:?}", caps.formats);
        println!("present modes:   {:?}", caps.present_modes);
        println!("alpha modes:     {:?}", caps.alpha_modes);
        println!("usages:          {:?}", caps.usages);
        let mut config = surface.get_default_config(&adapter, width, height).expect("config");
        if let Some(f) = caps.formats.iter().find(|f| !f.is_srgb()) {
            config.format = *f;
        }
        if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
            config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        }
        println!("config: {:?} {:?} {:?} {}x{}", config.format, config.present_mode, config.alpha_mode, width, height);
        surface.configure(&device, &config);
        self.gpu = Some(Gpu { device, queue, surface, config });
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(gpu) = &mut self.gpu {
            gpu.config.width = width;
            gpu.config.height = height;
            gpu.surface.configure(&gpu.device, &gpu.config);
        }
    }

    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            other => {
                eprintln!("no frame: {other:?}");
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spike"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.40, g: 0.31, b: 0.64, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(frame);
        self.frames += 1;
    }
}

impl CompositorHandler for Spike {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, new_factor: i32) {
        println!("scale_factor_changed {new_factor}");
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, output: &wl_output::WlOutput) {
        println!("surface_enter {:?}", self.outputs.info(output).and_then(|i| i.name));
    }
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Spike {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if let Some(i) = self.outputs.info(&output) {
            println!("output {:?} {:?} {:?} scale {} logical {:?}", i.name, i.model, i.description, i.scale_factor, i.logical_size);
        }
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Spike {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        println!("closed by the compositor");
        self.closed = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, configure: LayerSurfaceConfigure, _: u32) {
        let (w, h) = configure.new_size;
        println!("configure {w}x{h}");
        self.configures.push((w, h));
        if self.gpu.is_none() {
            self.create_gpu(w.max(1), h.max(1));
        } else {
            self.resize(w.max(1), h.max(1));
        }
        self.draw();
    }
}

impl ProvidesRegistryState for Spike {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_registry!(Spike);
smithay_client_toolkit::delegate_dispatch2!(Spike);

fn main() {
    let secs: u64 = std::env::var("SPIKE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
    let conn = Connection::connect_to_env().expect("no Wayland connection");
    let (globals, mut queue) = registry_queue_init(&conn).expect("registry");
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let shell = LayerShell::bind(&globals, &qh).expect("zwlr_layer_shell_v1 is not offered");
    let surface = compositor.create_surface(&qh);
    let layer = shell.create_layer_surface(&qh, surface, Layer::Top, Some("tre-spike"), None);
    layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, 32);
    layer.set_exclusive_zone(32);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.commit();
    let mut spike = Spike {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        layer,
        conn: conn.clone(),
        gpu: None,
        configures: Vec::new(),
        frames: 0,
        closed: false,
    };
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end && !spike.closed {
        queue.flush().ok();
        queue.dispatch_pending(&mut spike).expect("dispatch");
        if let Some(guard) = queue.prepare_read() {
            let fd = guard.connection_fd();
            let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let _borrow: BorrowedFd<'_> = fd;
            unsafe { libc::poll(&mut p, 1, 100) };
            if p.revents & libc::POLLIN != 0 {
                guard.read().ok();
            }
        }
        queue.dispatch_pending(&mut spike).expect("dispatch");
    }
    println!("done: configures {:?}, frames drawn {}", spike.configures, spike.frames);
}
