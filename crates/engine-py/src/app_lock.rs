//! New: how `App.lock_session` is wired into `App.run`: the lock hooks the platform loop calls to
//! make a window per output, to hear what the lock does, and to reconfigure a lock window's
//! swapchain. A child module of `app` for its private types (`WindowSetup`, `GpuState`,
//! `WindowRuntime`, `LiveRun`). Everything here runs on the loop thread.

use engine_platform::LockHooks;
use engine_platform::outputs::OutputInfo;

use super::*;
use crate::lock_api::{LockRun, PyLockWindow};

impl GpuState {
    /// For a lock surface the loop is about to ack: waits until the device is idle (no present is
    /// in flight, so none can commit between the ack and the viewport destination it sets), then
    /// reconfigures the swapchain to `width` x `height` physical pixels. `false`: the frame is not
    /// drawn (the wait failed). Does not engage resize pacing: a lock surface is always presented
    /// with the display's own pacing.
    fn reconfigure_idle(&mut self, width: u32, height: u32) -> bool {
        if self
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .is_err()
        {
            return false;
        }
        let (width, height) = self.fit(width, height);
        if width == 0 || height == 0 {
            return false;
        }
        if (self.surface_config.width, self.surface_config.height) != (width, height) {
            self.surface_config.width = width;
            self.surface_config.height = height;
            self.surface.configure(&self.device, &self.surface_config);
            self.renderer.resize(&self.device, width, height);
        }
        true
    }
}

/// The hooks for this run. `cell` is the app's lock (read at every call: `lock_session` may come
/// after `run()` started); `setups` and `runtimes` are the run's; `scheme` and `defaults` are what
/// the app gives each window it opens.
pub(super) fn hooks(
    cell: Rc<RefCell<Option<LockRun>>>,
    setups: Rc<RefCell<Vec<WindowSetup>>>,
    runtimes: Rc<RefCell<HashMap<WindowId, WindowRuntime>>>,
    live: Rc<RefCell<Option<LiveRun>>>,
    scheme: crate::scheme::Setting,
    defaults: crate::defaults::SharedDefaults,
) -> LockHooks {
    // The windows the factory made, kept alive for the run (their handles are shared with `setups`).
    let made: Rc<RefCell<Vec<Py<PyAny>>>> = Rc::default();
    let cell_for_output = cell.clone();
    LockHooks {
        on_output: Box::new(move |info: &OutputInfo| -> Option<u64> {
            Python::attach(|py| {
                let factory = cell_for_output
                    .borrow()
                    .as_ref()
                    .map(|run| run.make_window.clone_ref(py))?;
                let output = Py::new(py, crate::outputs::PyOutput::new(info.clone())).ok()?;
                // A factory that raises leaves the output blank, which is safe: the compositor
                // shows a solid color there.
                let window = match factory.call1(py, (output,)) {
                    Ok(window) => window,
                    Err(err) => {
                        crate::dispatch::log_uncaught_exception(&err, py);
                        return None;
                    }
                };
                let Ok(window) = window.bind(py).cast::<PyLockWindow>() else {
                    tracing::error!(
                        output = %info.name,
                        "make_window must return a LockWindow; the output stays blank"
                    );
                    return None;
                };
                if made
                    .borrow()
                    .iter()
                    .any(|known| known.as_ptr() == window.as_ptr())
                {
                    tracing::error!(
                        output = %info.name,
                        "make_window returned a LockWindow it returned before: one window per \
                         output; the output stays blank"
                    );
                    return None;
                }
                let handles = window.as_super().borrow().handles.clone();
                handles.scheme.set_inherited(scheme);
                handles.sync_scheme();
                *handles.app_defaults.borrow_mut() = Some(defaults.clone());
                return_to_real_time(&handles);
                let index = {
                    let mut setups = setups.borrow_mut();
                    setups.push(WindowSetup {
                        handles,
                        title: String::new(),
                    });
                    setups.len() - 1
                };
                if let Some(live) = live.borrow().as_ref() {
                    attach_waker(&setups.borrow()[index], &live.waker, &live.alarm);
                }
                made.borrow_mut().push(window.clone().into_any().unbind());
                Some(index as u64)
            })
        }),
        on_notice: Box::new(move |notice| {
            Python::attach(|py| {
                let shared = cell.borrow().as_ref().map(|run| run.shared.clone());
                if let Some(shared) = shared {
                    shared.notice(py, notice);
                }
            });
        }),
        // Called by the loop right before it acks the configure: reconfigure with no present in
        // flight (the 2a contract of `LockHooks::on_resize`).
        on_resize: Box::new(move |window_id, width, height| {
            let Ok(mut runtimes) = runtimes.try_borrow_mut() else {
                return false;
            };
            runtimes
                .get_mut(&window_id)
                .is_some_and(|runtime| runtime.gpu.reconfigure_idle(width, height))
        }),
    }
}
