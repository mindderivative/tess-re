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

use engine_core::{
    InputEvent, Key, NodeId, NodeKind, PaintProperties, PointerButton, ScrollDelta, TextAlign,
    TextState, TouchPhase, Tree,
};
use peniko::kurbo::Point;
use engine_render::{Damage, WindowRenderer, linear_surface_format};
use peniko::Color;
use taffy::prelude::{AlignItems, AvailableSpace, FlexDirection, Size, Style, length, percent};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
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
        touch::TouchHandler,
    },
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
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface, wl_touch},
};

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: WindowRenderer,
}

struct Spike {
    registry: RegistryState,
    seats: SeatState,
    log: Vec<String>,
    last_press: Option<Instant>,
    started: Instant,
    shift: bool,
    outputs: OutputState,
    layer: LayerSurface,
    conn: Connection,
    gpu: Option<Gpu>,
    configures: Vec<(u32, u32)>,
    tree: Tree,
    root: NodeId,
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
        if let Some(f) = linear_surface_format(&caps.formats) {
            config.format = f;
        }
        let persistent = caps.usages.contains(wgpu::TextureUsages::COPY_DST);
        if persistent {
            config.usage |= wgpu::TextureUsages::COPY_DST;
        }
        config.usage |= wgpu::TextureUsages::COPY_SRC; // spike only: the readback
        if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
            config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        }
        println!("config: {:?} {:?} {:?} {}x{}", config.format, config.present_mode, config.alpha_mode, width, height);
        surface.configure(&device, &config);
        let renderer = WindowRenderer::new(&device, config.format, width, height, persistent);
        println!("persistent target: {}", renderer.has_persistent_target());
        self.gpu = Some(Gpu { device, queue, surface, config, renderer });
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(gpu) = &mut self.gpu {
            gpu.config.width = width;
            gpu.config.height = height;
            gpu.surface.configure(&gpu.device, &gpu.config);
            gpu.renderer.resize(&gpu.device, width, height);
        }
        self.tree.compute_layout(
            self.root,
            Size { width: AvailableSpace::Definite(width as f32), height: AvailableSpace::Definite(height as f32) },
        );
    }

    /// What the engine makes of one event: the same `Tree::dispatch` winit's path calls.
    fn feed(&mut self, event: InputEvent) {
        let label = format!("{event:?}");
        let outcome = self.tree.dispatch(self.root, event, Instant::now());
        let line = format!("{:>6.2}s {label} -> {outcome:?}", self.started.elapsed().as_secs_f64());
        if self.log.len() < 60 {
            println!("{line}");
        }
        self.log.push(line);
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
        let (w, h) = (gpu.config.width as u16, gpu.config.height as u16);
        let damage = gpu.renderer.prepare(&self.tree, self.root, w, h, true, &gpu.device, &gpu.queue);
        if damage == Damage::None {
            return;
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.renderer.draw(&self.tree, self.root, w, h, &damage, &gpu.device, &gpu.queue, &mut encoder, &frame.texture, &view);
        // Spike only: read the first frame back, to see what was drawn.
        let readback = (self.frames == 0).then(|| {
            let (bw, bh) = (gpu.config.width, gpu.config.height);
            let bytes_per_row = (bw * 4).next_multiple_of(256);
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: u64::from(bytes_per_row * bh),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                frame.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: None },
                },
                wgpu::Extent3d { width: bw, height: bh, depth_or_array_layers: 1 },
            );
            (buffer, bw, bh, bytes_per_row)
        });
        gpu.queue.submit([encoder.finish()]);
        if let Some((buffer, bw, bh, bytes_per_row)) = readback {
            let slice = buffer.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            gpu.device.poll(wgpu::PollType::wait_indefinitely()).ok();
            let data = slice.get_mapped_range().expect("map");
            let mut ppm = format!("P6\n{bw} {bh}\n255\n").into_bytes();
            for y in 0..bh {
                for x in 0..bw {
                    let i = (y * bytes_per_row + x * 4) as usize;
                    ppm.extend_from_slice(&[data[i + 2], data[i + 1], data[i]]); // BGRA
                }
            }
            std::fs::write("/tmp/spike_frame.ppm", ppm).ok();
            println!("first frame read back to /tmp/spike_frame.ppm");
        }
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
            println!("output {:?} {:?} {:?} scale {} logical {:?} at {:?}", i.name, i.model, i.description, i.scale_factor, i.logical_size, i.logical_position);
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
        }
        self.resize(w.max(1), h.max(1));
        self.draw();
    }
}

impl ProvidesRegistryState for Spike {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Spike);
smithay_client_toolkit::delegate_dispatch2!(Spike);

fn paint(color: Color, radius: f64) -> PaintProperties {
    PaintProperties::new(color, radius, 1.0)
}

/// A bar's worth of tre scene: a row with a swatch and a label.
fn build_tree() -> (Tree, NodeId) {
    let mut tree = Tree::new();
    let bar = tree.insert(
        NodeKind::Container,
        Style {
            size: Size { width: percent(1.0), height: percent(1.0) },
            flex_direction: FlexDirection::Row,
            align_items: Some(AlignItems::CENTER),
            gap: Size { width: length(10.0), height: length(0.0) },
            padding: taffy::Rect { left: length(10.0), right: length(10.0), top: length(0.0), bottom: length(0.0) },
            ..Default::default()
        },
        paint(Color::from_rgba8(0x67, 0x50, 0xA4, 0xFF), 0.0),
    );
    let swatch = tree.insert(
        NodeKind::Rect,
        Style { size: Size { width: length(18.0), height: length(18.0) }, ..Default::default() },
        paint(Color::from_rgba8(0xE8, 0xB4, 0x4C, 0xFF), 9.0),
    );
    let label = tree.insert(
        NodeKind::Text(TextState {
            content: "tre on a layer surface".to_string(),
            font_family: "Roboto".to_string(),
            font_weight: 500.0,
            font_size: 15.0,
            align: TextAlign::Start,
            line_height: None,
            options: Default::default(),
        }),
        Style { size: Size { width: length(300.0), height: length(20.0) }, ..Default::default() },
        paint(Color::from_rgba8(0xFF, 0xFF, 0xFF, 0xFF), 0.0),
    );
    tree.add_child(bar, swatch);
    tree.add_child(bar, label);
    (tree, bar)
}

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
    layer.set_keyboard_interactivity(match std::env::var("SPIKE_KB").as_deref() { Ok("on_demand") => KeyboardInteractivity::OnDemand, Ok("exclusive") => KeyboardInteractivity::Exclusive, _ => KeyboardInteractivity::None });
    layer.commit();
    let (tree, root) = build_tree();
    let mut spike = Spike {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        log: Vec::new(),
        last_press: None,
        started: Instant::now(),
        shift: false,
        outputs: OutputState::new(&globals, &qh),
        layer,
        conn: conn.clone(),
        gpu: None,
        configures: Vec::new(),
        tree,
        root,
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

fn button_of(code: u32) -> PointerButton {
    match code {
        0x110 => PointerButton::Primary,
        0x111 => PointerButton::Secondary,
        0x112 => PointerButton::Middle,
        0x113 => PointerButton::Back,
        _ => PointerButton::Forward,
    }
}

fn key_of(keysym: Keysym) -> Option<Key> {
    Some(match keysym {
        Keysym::Tab => Key::Tab,
        Keysym::Return | Keysym::KP_Enter => Key::Enter,
        Keysym::space => Key::Space,
        Keysym::Escape => Key::Escape,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete => Key::Delete,
        Keysym::Left => Key::ArrowLeft,
        Keysym::Right => Key::ArrowRight,
        Keysym::Up => Key::ArrowUp,
        Keysym::Down => Key::ArrowDown,
        Keysym::Home => Key::Home,
        Keysym::End => Key::End,
        Keysym::Page_Up => Key::PageUp,
        Keysym::Page_Down => Key::PageDown,
        _ => return None,
    })
}

impl SeatHandler for Spike {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        println!("seat capability {capability:?}");
        match capability {
            Capability::Pointer => {
                self.seats.get_pointer(qh, &seat).ok();
            }
            // No key repeat here: sctk offers it only through calloop (`get_keyboard_with_repeat`).
            Capability::Keyboard => {
                self.seats.get_keyboard(qh, &seat, None).ok();
            }
            Capability::Touch => {
                self.seats.get_touch(qh, &seat).ok();
            }
            _ => {}
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, _: Capability) {}
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Spike {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            let position = Point::new(event.position.0, event.position.1);
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.feed(InputEvent::PointerMoved { position })
                }
                PointerEventKind::Leave { .. } => self.feed(InputEvent::PointerLeft),
                PointerEventKind::Press { button, .. } => {
                    self.last_press = Some(Instant::now());
                    self.feed(InputEvent::PointerPressed { position, button: button_of(button) })
                }
                PointerEventKind::Release { button, .. } => {
                    self.feed(InputEvent::PointerReleased { position, button: button_of(button) })
                }
                PointerEventKind::Axis { vertical, horizontal, .. } => self.feed(InputEvent::Scroll {
                    delta: ScrollDelta::Pixels(horizontal.absolute, vertical.absolute),
                    position,
                }),
            }
        }
    }
}

impl KeyboardHandler for Spike {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {
        println!("keyboard focus: enter");
        self.feed(InputEvent::Focused { focused: true });
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        println!("keyboard focus: leave");
        self.feed(InputEvent::Focused { focused: false });
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        let shift = self.shift;
        if let Some(key) = key_of(event.keysym) {
            self.feed(InputEvent::KeyPressed { key, shift });
        }
        if let Some(text) = event.utf8.filter(|t| t.chars().all(|c| !c.is_control())) {
            self.feed(InputEvent::TextInput(text));
        }
    }
    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        if let Some(key) = key_of(event.keysym) {
            let shift = self.shift;
            self.feed(InputEvent::KeyReleased { key, shift });
        }
    }
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: RawModifiers, _: u32) {
        self.shift = modifiers.shift;
    }
}

impl TouchHandler for Spike {
    fn down(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, _: u32, _: wl_surface::WlSurface, id: i32, position: (f64, f64)) {
        self.feed(InputEvent::Touch { id: id as u64, phase: TouchPhase::Started, position: Point::new(position.0, position.1) });
    }
    fn up(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, _: u32, id: i32) {
        self.feed(InputEvent::Touch { id: id as u64, phase: TouchPhase::Ended, position: Point::new(0.0, 0.0) });
    }
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: u32, id: i32, position: (f64, f64)) {
        self.feed(InputEvent::Touch { id: id as u64, phase: TouchPhase::Moved, position: Point::new(position.0, position.1) });
    }
    fn shape(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: i32, _: f64, _: f64) {}
    fn orientation(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch, _: i32, _: f64) {}
    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {
        println!("touch cancel");
    }
}
