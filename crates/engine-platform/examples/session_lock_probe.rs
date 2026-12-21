//! A probe for the session lock, for a private sway (`tests/test_session_lock_live.py`): asks
//! the compositor for the lock, draws a solid color on every output's lock surface through the
//! real wgpu present path (Vulkan WSI, as a `LayerWindow` is drawn), and reports on stdout.
//!
//! Lines on stdout (one event per line, flushed at once):
//! * `REQUESTED`: the lock request was sent. `REFUSED <why>`: it was not (exit status 64).
//! * `OUTPUT <name> <w>x<h>`: an output was given a lock surface.
//! * `PRESENTED <w> <h>`: the first frame of a surface was presented (after its ack).
//! * `STATE <state>`; `LOCKED` once the compositor says so; `FINISHED refused|ended`.
//! * `UNLOCK <outcome>` after the `unlock` command, then `UNLOCKED` when it was confirmed.
//!
//! Commands on stdin, one per line: `unlock` (unlocks from the loop thread in the next frame,
//! and stops the loop once confirmed: the process then exits 0), `stop` (end the loop while
//! locked: the process exits 70), `status` (print `STATUS <state>`).
//!
//! The color is `PROBE_COLOR` (hex `rrggbb`, default `1a73e8`). Nothing typed is ever logged:
//! the input callback ignores its events.
//!
//! Exit status: the lock's own (see `engine_platform::lock_exit_status`): 0 after a confirmed
//! unlock, 64 a refusal, 65 the compositor ended the lock, 70 whenever a lock may still be held.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::BufRead;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use engine_platform::layer::{LayerHooks, LayerSurfaceInfo};
use engine_platform::outputs::OutputInfo;
use engine_platform::{
    EventLoopWaker, LockHandle, LockHooks, LockNotice, LockState, LoopOptions, UnlockOutcome,
    run_windowed_multi_with,
};
use winit::raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use winit::window::WindowId;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    color: wgpu::Color,
    presented: bool,
}

type Gpus = Rc<RefCell<HashMap<WindowId, Gpu>>>;

fn parse_color() -> [u8; 3] {
    let text = std::env::var("PROBE_COLOR").unwrap_or_else(|_| "1a73e8".to_string());
    let value = u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or(0x1a73e8);
    [(value >> 16) as u8, (value >> 8) as u8, value as u8]
}

fn make_gpu(info: &LayerSurfaceInfo, color: [u8; 3]) -> Result<Gpu, String> {
    let instance = wgpu::Instance::default();
    // SAFETY: both pointers name live Wayland objects of the lock surface, which
    // `LayerEvent::Created` promised; the wgpu surface is dropped before the loop asks for the
    // Wayland surface to be released.
    let surface = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
                info.display.0,
            ))),
            raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(info.surface.0)),
        })
    }
    .map_err(|err| format!("no GPU surface: {err}"))?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::default(),
        force_fallback_adapter: false,
        compatible_surface: Some(&surface),
        apply_limit_buckets: false,
    }))
    .map_err(|err| format!("no GPU adapter: {err}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("session lock probe"),
        ..Default::default()
    }))
    .map_err(|err| format!("no GPU device: {err}"))?;
    let capabilities = surface.get_capabilities(&adapter);
    let mut config = surface
        .get_default_config(&adapter, info.width.max(1), info.height.max(1))
        .ok_or("the surface is not supported by the adapter")?;
    // Not an sRGB format: the clear color is then the byte values on screen.
    if let Some(format) = capabilities.formats.iter().copied().find(|f| !f.is_srgb()) {
        config.format = format;
    }
    config.present_mode = wgpu::PresentMode::Fifo;
    surface.configure(&device, &config);
    let channel = |value: u8| f64::from(value) / 255.0;
    Ok(Gpu {
        device,
        queue,
        surface,
        config,
        color: wgpu::Color {
            r: channel(color[0]),
            g: channel(color[1]),
            b: channel(color[2]),
            a: 1.0,
        },
        presented: false,
    })
}

/// Clears the surface to the color and presents it: the one buffer commit of the frame.
fn draw(gpu: &mut Gpu) {
    let output = match gpu.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(output)
        | wgpu::CurrentSurfaceTexture::Suboptimal(output) => output,
        _ => {
            gpu.surface.configure(&gpu.device, &gpu.config);
            println!("FRAME_SKIPPED");
            return;
        }
    };
    let view = output
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("session lock probe clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(gpu.color),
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
    gpu.queue.present(output);
    if !gpu.presented {
        gpu.presented = true;
        println!("PRESENTED {} {}", gpu.config.width, gpu.config.height);
    }
}

fn main() {
    let color = parse_color();
    let gpus: Gpus = Rc::default();
    let handle_slot: Arc<Mutex<Option<LockHandle>>> = Arc::default();
    let next_token = Rc::new(std::cell::Cell::new(0u64));

    let layer_hooks = {
        let created = Rc::clone(&gpus);
        let shutdown = Rc::clone(&gpus);
        LayerHooks {
            on_created: Box::new(move |wid, _token, info| match make_gpu(&info, color) {
                Ok(gpu) => {
                    created.borrow_mut().insert(wid, gpu);
                    true
                }
                Err(message) => {
                    println!("GPU_FAILED {message}");
                    false
                }
            }),
            on_notice: Box::new(|_wid, _token, notice| println!("NOTICE {notice:?}")),
            on_output: Box::new(|_| {}),
            watch_outputs: false,
            on_shutdown: Box::new(move || shutdown.borrow_mut().clear()),
        }
    };

    let lock_hooks = {
        let slot = Arc::clone(&handle_slot);
        let resize_gpus = Rc::clone(&gpus);
        let token = Rc::clone(&next_token);
        LockHooks {
            on_output: Box::new(move |info: &OutputInfo| {
                println!("OUTPUT {} {}x{}", info.name, info.width, info.height);
                let n = token.get();
                token.set(n + 1);
                Some(n)
            }),
            on_notice: Box::new(move |notice| match notice {
                LockNotice::Requested(handle) => {
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
                    println!("REQUESTED");
                }
                LockNotice::Refused(refusal) => {
                    println!("REFUSED {refusal}");
                    // Never `std::process::exit`: it would skip the lock's own exit rule.
                    engine_platform::lock_exit_now(refusal.exit_status());
                }
                LockNotice::State(state) => {
                    println!("STATE {state:?}");
                    match state {
                        LockState::Locked => println!("LOCKED"),
                        LockState::Refused => {
                            println!("FINISHED refused");
                            engine_platform::lock_exit_now(
                                engine_platform::lock_exit_status().unwrap_or(64),
                            );
                        }
                        LockState::Ended => {
                            println!("FINISHED ended");
                            engine_platform::lock_exit_now(
                                engine_platform::lock_exit_status().unwrap_or(65),
                            );
                        }
                        LockState::Unlocked => println!("UNLOCKED"),
                        _ => {}
                    }
                }
            }),
            // Reconfigure now, with no present in flight (the ack follows at once).
            on_resize: Box::new(move |wid, width, height| {
                let mut gpus = resize_gpus.borrow_mut();
                let Some(gpu) = gpus.get_mut(&wid) else {
                    return false;
                };
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
                if (gpu.config.width, gpu.config.height) != (width, height) {
                    gpu.config.width = width.max(1);
                    gpu.config.height = height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
                true
            }),
            // The probe has no text field: a typed character is dropped (and wiped).
            on_secret: Box::new(|_, _| {}),
        }
    };

    let frame_gpus = Rc::clone(&gpus);
    let slot_for_frame = Arc::clone(&handle_slot);
    // The unlock runs on the loop thread (the only committer of a lock surface), in a frame
    // the stdin thread wakes: no frame can be drawn while it runs.
    let unlock_asked = Arc::new(AtomicBool::new(false));
    let unlock_asked_for_stdin = Arc::clone(&unlock_asked);
    let loop_waker: Rc<RefCell<Option<EventLoopWaker>>> = Rc::default();
    let loop_waker_for_setup = Rc::clone(&loop_waker);
    let result = run_windowed_multi_with(
        // No ordinary window: a locker process has lock windows only.
        |_id, _token, _window| false,
        move |wid, _frame, _os_requested| {
            if unlock_asked.swap(false, Ordering::SeqCst) {
                let handle = slot_for_frame
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                match handle {
                    Some(handle) => {
                        let outcome = handle.unlock();
                        println!("UNLOCK {outcome:?}");
                        if outcome == UnlockOutcome::Confirmed
                            && let Some(waker) = loop_waker.borrow().as_ref()
                        {
                            // The process then leaves with status 0.
                            waker.stop();
                        }
                    }
                    None => println!("UNLOCK no-handle"),
                }
                return false;
            }
            if let Some(gpu) = frame_gpus.borrow_mut().get_mut(&wid) {
                draw(gpu);
            }
            false
        },
        |_wid| accesskit::TreeUpdate {
            nodes: vec![(
                accesskit::NodeId(0),
                accesskit::Node::new(accesskit::Role::Window),
            )],
            tree: Some(accesskit::TreeInfo::new(accesskit::NodeId(0))),
            tree_id: accesskit::TreeId::ROOT,
            focus: accesskit::NodeId(0),
        },
        // Input is ignored, never logged: a lock window can receive a password.
        |_wid, _event| {},
        |_wid, _request| {},
        |_wid, _lifecycle| true,
        move |_opener, waker| {
            *loop_waker_for_setup.borrow_mut() = Some(waker.clone());
            let waker_for_stdin = waker.clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    match line.trim() {
                        "unlock" => {
                            unlock_asked_for_stdin.store(true, Ordering::SeqCst);
                            waker_for_stdin.wake();
                        }
                        "stop" => {
                            waker_for_stdin.stop();
                        }
                        "status" => println!("STATUS {:?}", engine_platform::lock_state()),
                        _ => {}
                    }
                }
            });
            println!("PROBE_START");
            waker.lock_session();
        },
        None,
        Some(layer_hooks),
        LoopOptions {
            keep_alive: true,
            on_wake: None,
            lock: Some(lock_hooks),
        },
    );
    if let Err(error) = result {
        eprintln!("session_lock_probe: the event loop failed: {error}");
        engine_platform::lock_exit_now(1);
    }
    engine_platform::lock_exit_now(engine_platform::lock_exit_status().unwrap_or(0));
}
