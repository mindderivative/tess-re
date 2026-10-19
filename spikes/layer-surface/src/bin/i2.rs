//! #196 step 4 (I2): share winit's Wayland connection. An ordinary winit window, and
//! beside it, in the same process, a layer surface made on a second event queue of the
//! *same* `wl_display` (taken from winit's raw display handle). Both draw through one
//! wgpu device. Logs the pointer events each side sees. Throwaway.
//!
//! `SPIKE_SECS` (default 15) is how long it runs.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
    },
};
use wayland_backend::client::Backend;
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

type Log = Arc<Mutex<Vec<String>>>;

fn note(log: &Log, who: &str, what: String) {
    let line = format!("{who}: {what}");
    println!("{line}");
    log.lock().unwrap().push(line);
}

// ---- the layer side, on its own queue and thread, on winit's wl_display ----

struct Layer2 {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    layer: LayerSurface,
    instance: wgpu::Instance,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    display: NonNull<c_void>,
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    log: Log,
    done: bool,
}

// The raw display pointer is only used to build the wgpu surface on this thread.
unsafe impl Send for Layer2 {}

fn clear(device: &wgpu::Device, queue: &wgpu::Queue, surface: &wgpu::Surface, color: wgpu::Color) {
    let wgpu::CurrentSurfaceTexture::Success(frame) = surface.get_current_texture() else { return };
    let view = frame.texture.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(color), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    }));
    queue.submit([enc.finish()]);
    queue.present(frame);
}

impl LayerShellHandler for Layer2 {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        note(&self.log, "layer", "closed".into());
        self.done = true;
    }
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface, c: LayerSurfaceConfigure, _: u32) {
        let (w, h) = (c.new_size.0.max(1), c.new_size.1.max(1));
        note(&self.log, "layer", format!("configure {w}x{h}"));
        if self.surface.is_none() {
            let sp = NonNull::new(self.layer.wl_surface().id().as_ptr() as *mut c_void).unwrap();
            let surface = unsafe {
                self.instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(self.display))),
                    raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(sp)),
                })
            }
            .expect("layer wgpu surface");
            let adapter = pollster::block_on(self.instance.request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            }))
            .unwrap();
            let config = surface.get_default_config(&adapter, w, h).unwrap();
            surface.configure(&self.device, &config);
            self.surface = Some((surface, config));
        }
        if let Some((surface, config)) = &mut self.surface {
            config.width = w;
            config.height = h;
            surface.configure(&self.device, config);
            clear(&self.device, &self.queue, surface, wgpu::Color { r: 0.4, g: 0.3, b: 0.65, a: 1.0 });
        }
    }
}
impl CompositorHandler for Layer2 {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}
impl OutputHandler for Layer2 {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}
impl SeatHandler for Layer2 {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, cap: Capability) {
        if cap == Capability::Keyboard {
            self.seats.get_keyboard(qh, &seat, None).ok();
            note(&self.log, "layer", "got its own wl_keyboard".into());
        }
        if cap == Capability::Pointer {
            self.seats.get_pointer(qh, &seat).ok();
            note(&self.log, "layer", "got its own wl_pointer".into());
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}
impl PointerHandler for Layer2 {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for e in events {
            let kind = match e.kind {
                PointerEventKind::Enter { .. } => "enter",
                PointerEventKind::Leave { .. } => "leave",
                PointerEventKind::Motion { .. } => "motion",
                PointerEventKind::Press { .. } => "press",
                PointerEventKind::Release { .. } => "release",
                PointerEventKind::Axis { .. } => "axis",
            };
            let is_ours = e.surface == *self.layer.wl_surface();
            note(&self.log, "layer", format!("pointer {kind} {:?} (our surface: {is_ours})", e.position));
        }
    }
}
impl KeyboardHandler for Layer2 {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, s: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {
        note(&self.log, "layer", format!("keyboard enter (our surface: {})", *s == *self.layer.wl_surface()));
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, s: &wl_surface::WlSurface, _: u32) {
        note(&self.log, "layer", format!("keyboard leave (our surface: {})", *s == *self.layer.wl_surface()));
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, e: KeyEvent) {
        note(&self.log, "layer", format!("key {:?}", e.utf8));
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: Modifiers, _: RawModifiers, _: u32) {}
}
impl ProvidesRegistryState for Layer2 {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
delegate_registry!(Layer2);
smithay_client_toolkit::delegate_dispatch2!(Layer2);

fn run_layer(display: NonNull<c_void>, instance: wgpu::Instance, device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>, log: Log, end: Instant) {
    // The same wl_display winit uses, wrapped; a second event queue on it.
    let backend = unsafe { Backend::from_foreign_display(display.as_ptr() as *mut _) };
    let conn = Connection::from_backend(backend);
    let (globals, mut eq) = registry_queue_init(&conn).expect("registry on the shared display");
    let qh = eq.handle();
    let compositor = CompositorState::bind(&globals, &qh).unwrap();
    let shell = LayerShell::bind(&globals, &qh).unwrap();
    let surface = compositor.create_surface(&qh);
    let layer = shell.create_layer_surface(&qh, surface, Layer::Top, Some("tre-spike-i2"), None);
    layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
    layer.set_size(0, 32);
    layer.set_exclusive_zone(32);
    layer.set_keyboard_interactivity(if std::env::var("SPIKE_KB").as_deref() == Ok("on_demand") { KeyboardInteractivity::OnDemand } else { KeyboardInteractivity::None });
    layer.commit();
    let mut state = Layer2 {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        layer,
        instance,
        device,
        queue,
        display,
        surface: None,
        log: log.clone(),
        done: false,
    };
    while Instant::now() < end && !state.done {
        // `blocking_dispatch` would wait forever once the window goes quiet; this queue
        // shares the socket with winit's, so read only when libwayland says it is ours.
        eq.flush().ok();
        eq.dispatch_pending(&mut state).unwrap();
        if let Some(guard) = eq.prepare_read() {
            let fd = guard.connection_fd();
            let mut p = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&fd), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut p, 1, 50) };
            if p.revents & libc::POLLIN != 0 {
                guard.read().ok();
            }
        }
        eq.dispatch_pending(&mut state).unwrap();
    }
    note(&log, "layer", "thread finished".into());
}

// ---- the winit side ----

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<(wgpu::Instance, Arc<wgpu::Device>, Arc<wgpu::Queue>, wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    log: Log,
    end: Instant,
    layer_started: bool,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("tre-spike-i2 winit window").with_inner_size(winit::dpi::LogicalSize::new(480, 240))).unwrap());
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), ..Default::default() })).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let size = window.inner_size();
        let config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).unwrap();
        surface.configure(&device, &config);
        let (device, queue) = (Arc::new(device), Arc::new(queue));
        // The display pointer winit gives out, the one the layer side shares.
        let RawDisplayHandle::Wayland(h) = window.display_handle().unwrap().as_raw() else { panic!("not Wayland") };
        let display = h.display;
        note(&self.log, "winit", format!("window up, wl_display {:p}", display.as_ptr()));
        if !self.layer_started {
            self.layer_started = true;
            let (i, d, q, l, end) = (instance.clone(), device.clone(), queue.clone(), self.log.clone(), self.end);
            let display = SendPtr(display);
            std::thread::spawn(move || {
                let display = display;
                run_layer(display.0, i, d, q, l, end)
            });
        }
        self.gpu = Some((instance, device, queue, surface, config));
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                if let Some((_, device, queue, surface, _)) = &self.gpu {
                    clear(device, queue, surface, wgpu::Color { r: 0.1, g: 0.5, b: 0.3, a: 1.0 });
                }
            }
            WindowEvent::CursorEntered { .. } => note(&self.log, "winit", "cursor entered the window".into()),
            WindowEvent::CursorLeft { .. } => note(&self.log, "winit", "cursor left the window".into()),
            WindowEvent::CursorMoved { position, .. } => note(&self.log, "winit", format!("cursor moved {:.0},{:.0}", position.x, position.y)),
            WindowEvent::Focused(f) => note(&self.log, "winit", format!("window focused: {f}")),
            WindowEvent::KeyboardInput { event, .. } => note(&self.log, "winit", format!("key {:?} {:?}", event.state, event.text)),
            WindowEvent::MouseInput { state, .. } => note(&self.log, "winit", format!("mouse {state:?}")),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if Instant::now() >= self.end {
            el.exit();
        }
    }
}

struct SendPtr(NonNull<c_void>);
unsafe impl Send for SendPtr {}

fn main() {
    let secs: u64 = std::env::var("SPIKE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let end = Instant::now() + Duration::from_secs(secs);
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::WaitUntil(end));
    let mut app = App { window: None, gpu: None, log: log.clone(), end, layer_started: false };
    event_loop.run_app(&mut app).unwrap();
    println!("done; {} events logged", log.lock().unwrap().len());
}
