//! Window capture without Wayland in it (TRE-4, `docs/design/toplevel-capture.md`): the types, the
//! buffer-constraint and frame state machine of one `ext_image_copy_capture_session_v1`, and the
//! conversion from a shared-memory frame to RGBA. The thread that speaks the protocol is
//! `toplevel_host.rs` (Linux only); everything here takes plain numbers, so it is tested from
//! recorded event sequences with no compositor.
//!
//! **One frame at a time.** The protocol allows one frame object per session (`duplicate_frame`
//! otherwise), and the compositor may hold a `capture` for as long as the window does not change.
//! [`Session::request_frame`] therefore answers [`FrameRequest::Busy`] while a frame is in
//! flight, and the caller drops the request instead of queueing it: frames are dropped, not
//! queued.
//!
//! **Constraints.** The compositor sends `buffer_size`, any number of `shm_format` and
//! `dmabuf_format`, at most one `dmabuf_device`, then `done`; it may do so again when the size
//! changes. Only shared memory is used in this version: a session whose first batch has no
//! usable `shm_format` is [`SessionAction::Unsupported`]. A frame that fails with
//! `buffer_constraints` waits for the next batch before another is requested.
//!
//! **Pixels.** Only 32-bit formats are converted ([`ShmFormat`]); a frame is copied out of the
//! shared buffer to an owned RGBA `Vec` before the buffer is reused, and the `transform` the
//! compositor says it applied is undone, so the picture is upright. `ARGB`/`ABGR` alpha is kept
//! as written (the `wl_shm` convention is premultiplied); `XRGB`/`XBGR` give alpha 255.
//!
//! **Untrusted input.** Sizes and strides come from the compositor: they are checked against
//! [`MAX_BUFFER_BYTES`] and against the length of the buffer before anything is read.

/// Sessions one host keeps open at once.
pub const MAX_CAPTURES: usize = 8;
/// The largest buffer made for a session, in bytes (8192 by 8192 pixels of 4 bytes).
pub const MAX_BUFFER_BYTES: usize = 256 * 1024 * 1024;

/// Why a capture could not start or went on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    /// The compositor has no `ext_image_copy_capture_manager_v1` or no
    /// `ext_foreign_toplevel_image_capture_source_manager_v1`.
    NoProtocol,
    /// The window is not (any more) on the list.
    UnknownWindow,
    /// [`MAX_CAPTURES`] sessions are open.
    TooMany,
    /// The compositor offers no shared-memory format this host converts (dmabuf only, or
    /// formats of another layout).
    Unsupported,
    /// The window's buffer would be over [`MAX_BUFFER_BYTES`], or has no pixels.
    BadSize,
    /// The host thread is gone or did not answer.
    Thread,
}

/// Why a frame was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFailure {
    /// An unspecified runtime error; a later request may work.
    Unknown,
    /// The buffer no longer matched the session's constraints; the host makes a new one.
    BufferConstraints,
    /// The session has stopped (the window closed, or the user ended the capture).
    Stopped,
}

/// A 32-bit `wl_shm` format this module converts. Bytes are in memory order of the little-endian
/// word the format name spells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmFormat {
    Argb8888,
    Xrgb8888,
    Abgr8888,
    Xbgr8888,
}

impl ShmFormat {
    /// From the `wl_shm.format` code (`argb8888` 0, `xrgb8888` 1, the rest are their fourcc).
    pub fn from_wire(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Argb8888),
            1 => Some(Self::Xrgb8888),
            0x3432_4241 => Some(Self::Abgr8888), // 'AB24'
            0x3432_4258 => Some(Self::Xbgr8888), // 'XB24'
            _ => None,
        }
    }

    /// The `wl_shm.format` code.
    pub fn to_wire(self) -> u32 {
        match self {
            Self::Argb8888 => 0,
            Self::Xrgb8888 => 1,
            Self::Abgr8888 => 0x3432_4241,
            Self::Xbgr8888 => 0x3432_4258,
        }
    }

    /// Lower is better: formats with alpha first, then the order the compositors list.
    fn rank(self) -> u8 {
        match self {
            Self::Argb8888 => 0,
            Self::Abgr8888 => 1,
            Self::Xrgb8888 => 2,
            Self::Xbgr8888 => 3,
        }
    }
}

/// What the buffer for a session must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Constraints {
    pub width: u32,
    pub height: u32,
    pub format: ShmFormat,
}

impl Constraints {
    /// Bytes per row of the buffer the host makes (no padding).
    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }

    /// Bytes of the whole buffer.
    pub fn bytes(&self) -> usize {
        self.stride().saturating_mul(self.height as usize)
    }
}

/// A picture of a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, row by row, top row first, R G B A.
    pub rgba: Vec<u8>,
}

/// What the app hears about one capture. `capture` is the host's id for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureEvent {
    /// A requested frame, ready.
    Frame { capture: u64, frame: Frame },
    /// A requested frame failed; the session goes on unless `FrameFailure::Stopped`.
    Failed { capture: u64, reason: FrameFailure },
    /// The session is over (the window closed, the compositor stopped it, or it could not be
    /// made): no more frames, the id is not used again.
    Stopped {
        capture: u64,
        error: Option<CaptureError>,
    },
}

/// What the compositor said about the session's buffer constraints and its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    BufferSize {
        width: u32,
        height: u32,
    },
    ShmFormat(u32),
    /// A dmabuf format or device: noted, never used in this version.
    Dmabuf,
    Done,
    Stopped,
}

/// What the host must do after a [`SessionEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    /// Nothing (a batch in progress, or a repeat of what is known).
    None,
    /// Make a buffer of this size and format (replacing any older one).
    NewBuffer(Constraints),
    /// The batch has no format the host converts: end the session with
    /// [`CaptureError::Unsupported`].
    Unsupported,
    /// The batch is not usable (no size, over the limit): end the session with
    /// [`CaptureError::BadSize`].
    BadSize,
    /// The session ended: destroy it.
    Stopped,
}

/// The answer to [`Session::request_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameRequest {
    /// Make a frame with the current buffer attached, damaged whole, and `capture` it.
    Create,
    /// A frame is in flight, or the constraints are not settled: drop this request.
    Busy,
    /// The session is over.
    Ended,
}

/// What a frame event means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    /// Not the end of the frame (metadata), or an event of no frame in flight.
    Pending,
    /// The buffer has the picture; `transform` is what the compositor applied to it. Destroy the
    /// frame object.
    Ready { transform: u32 },
    /// Destroy the frame object; `Stopped` also ends the session.
    Failed(FrameFailure),
}

/// The state of one capture session.
#[derive(Debug)]
pub struct Session {
    // The batch being received.
    size: Option<(u32, u32)>,
    formats: Vec<ShmFormat>,
    saw_format: bool,
    // The settled constraints (None until the first `done`, and after `buffer_constraints`).
    settled: Option<Constraints>,
    in_flight: bool,
    transform: u32,
    stopped: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            size: None,
            formats: Vec::new(),
            saw_format: false,
            settled: None,
            in_flight: false,
            transform: 0,
            stopped: false,
        }
    }

    /// The constraints the buffer must match now, if settled.
    pub fn constraints(&self) -> Option<Constraints> {
        self.settled
    }

    /// Whether a frame has been asked for and not answered.
    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    /// Whether the session has ended.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn on_session(&mut self, event: SessionEvent) -> SessionAction {
        if self.stopped {
            return SessionAction::None;
        }
        match event {
            SessionEvent::BufferSize { width, height } => {
                self.size = Some((width, height));
                SessionAction::None
            }
            SessionEvent::ShmFormat(code) => {
                self.saw_format = true;
                if let Some(format) = ShmFormat::from_wire(code)
                    && !self.formats.contains(&format)
                {
                    self.formats.push(format);
                }
                SessionAction::None
            }
            SessionEvent::Dmabuf => SessionAction::None,
            SessionEvent::Done => {
                let size = self.size.take();
                let formats = std::mem::take(&mut self.formats);
                let saw_format = std::mem::take(&mut self.saw_format);
                let Some(format) = formats.iter().copied().min_by_key(|f| f.rank()) else {
                    // A batch with no format at all keeps the settled constraints (a size-only
                    // update would be a compositor bug we do not rely on); one with only
                    // formats we cannot convert is the dmabuf-only case.
                    return if saw_format || self.settled.is_none() {
                        self.settled = None;
                        SessionAction::Unsupported
                    } else {
                        SessionAction::None
                    };
                };
                let Some((width, height)) = size else {
                    self.settled = None;
                    return SessionAction::BadSize;
                };
                let constraints = Constraints {
                    width,
                    height,
                    format,
                };
                if width == 0 || height == 0 || constraints.bytes() > MAX_BUFFER_BYTES {
                    self.settled = None;
                    return SessionAction::BadSize;
                }
                if self.settled == Some(constraints) {
                    return SessionAction::None;
                }
                self.settled = Some(constraints);
                SessionAction::NewBuffer(constraints)
            }
            SessionEvent::Stopped => {
                self.stopped = true;
                self.in_flight = false;
                SessionAction::Stopped
            }
        }
    }

    /// The app wants a picture now.
    pub fn request_frame(&mut self) -> FrameRequest {
        if self.stopped {
            FrameRequest::Ended
        } else if self.in_flight || self.settled.is_none() {
            FrameRequest::Busy
        } else {
            self.in_flight = true;
            self.transform = 0;
            FrameRequest::Create
        }
    }

    /// The frame in flight is dropped by the host (its buffer is being replaced).
    pub fn cancel_frame(&mut self) {
        self.in_flight = false;
    }

    /// `transform` event of the frame in flight.
    pub fn on_transform(&mut self, transform: u32) {
        if self.in_flight {
            self.transform = transform;
        }
    }

    /// `ready` of the frame in flight.
    pub fn on_ready(&mut self) -> FrameOutcome {
        if !self.in_flight {
            return FrameOutcome::Pending;
        }
        self.in_flight = false;
        FrameOutcome::Ready {
            transform: self.transform,
        }
    }

    /// `failed(reason)` of the frame in flight (`reason` is the wire value).
    pub fn on_failed(&mut self, reason: u32) -> FrameOutcome {
        if !self.in_flight {
            return FrameOutcome::Pending;
        }
        self.in_flight = false;
        let reason = match reason {
            1 => {
                // The next batch settles the new size; no frame is asked for before it.
                self.settled = None;
                FrameFailure::BufferConstraints
            }
            2 => {
                self.stopped = true;
                FrameFailure::Stopped
            }
            _ => FrameFailure::Unknown,
        };
        FrameOutcome::Failed(reason)
    }
}

/// Copies a shared-memory frame to RGBA. `data` is the buffer, `stride` its bytes per row.
/// `None` when the numbers do not fit the data (never reads past `data`).
pub fn to_rgba(
    format: ShmFormat,
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Option<Vec<u8>> {
    let (w, h) = (width as usize, height as usize);
    let row = w.checked_mul(4)?;
    if w == 0 || h == 0 || stride < row {
        return None;
    }
    let needed = stride.checked_mul(h - 1)?.checked_add(row)?;
    if data.len() < needed || w.checked_mul(h)?.checked_mul(4)? > MAX_BUFFER_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for px in data[y * stride..y * stride + row].as_chunks::<4>().0 {
            // Memory order of the little-endian word: ARGB is B, G, R, A.
            let (r, g, b, a) = match format {
                ShmFormat::Argb8888 => (px[2], px[1], px[0], px[3]),
                ShmFormat::Xrgb8888 => (px[2], px[1], px[0], 255),
                ShmFormat::Abgr8888 => (px[0], px[1], px[2], px[3]),
                ShmFormat::Xbgr8888 => (px[0], px[1], px[2], 255),
            };
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(out)
}

/// Undoes the `wl_output.transform` the compositor applied to the buffer (`transform` is the
/// wire value 0 to 7: normal, 90, 180, 270, flipped, flipped-90, flipped-180, flipped-270, with
/// the rotation counter-clockwise and the flip a mirror about the vertical axis done first), so
/// the result is upright. An unknown value is taken as normal. Returns the new size and pixels.
pub fn upright(rgba: Vec<u8>, width: u32, height: u32, transform: u32) -> (u32, u32, Vec<u8>) {
    let t = if transform > 7 { 0 } else { transform };
    if t == 0 {
        return (width, height, rgba);
    }
    let (w, h) = (width as usize, height as usize);
    let rotation = t % 4;
    let flipped = t >= 4;
    // The upright picture's size: a quarter turn swaps the sides.
    let (uw, uh) = if rotation % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; rgba.len()];
    for uy in 0..uh {
        for ux in 0..uw {
            // Where the upright pixel (ux, uy) went in the buffer: mirror first, then rotate
            // counter-clockwise by `rotation` quarter turns.
            let mx = if flipped { uw - 1 - ux } else { ux };
            let (bx, by) = match rotation {
                0 => (mx, uy),
                // CCW 90 of an upright uw x uh picture: (x, y) -> (y, uw - 1 - x).
                1 => (uy, uw - 1 - mx),
                2 => (uw - 1 - mx, uh - 1 - uy),
                _ => (uh - 1 - uy, mx),
            };
            let from = (by * w + bx) * 4;
            let to = (uy * uw + ux) * 4;
            out[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
        }
    }
    (uw as u32, uh as u32, out)
}

/// Scales a picture down (never up) so it fits `max_width` by `max_height`, keeping the aspect
/// ratio, by averaging the source pixels each new pixel covers. A side of 0 in the limit means
/// "no limit" on that side. Returns the new size and pixels; a picture that already fits is
/// returned as it is.
pub fn fit(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32, Vec<u8>) {
    let limit_w = if max_width == 0 { width } else { max_width };
    let limit_h = if max_height == 0 { height } else { max_height };
    if width == 0 || height == 0 || (width <= limit_w && height <= limit_h) {
        return (width, height, rgba);
    }
    // The larger reduction wins; both sides stay at least 1.
    let scale = (f64::from(limit_w) / f64::from(width)).min(f64::from(limit_h) / f64::from(height));
    let new_w = ((f64::from(width) * scale).floor() as u32).clamp(1, width);
    let new_h = ((f64::from(height) * scale).floor() as u32).clamp(1, height);
    let (w, h, nw, nh) = (
        width as usize,
        height as usize,
        new_w as usize,
        new_h as usize,
    );
    let mut out = Vec::with_capacity(nw * nh * 4);
    for ny in 0..nh {
        let y0 = ny * h / nh;
        let y1 = ((ny + 1) * h / nh).max(y0 + 1).min(h);
        for nx in 0..nw {
            let x0 = nx * w / nw;
            let x1 = ((nx + 1) * w / nw).max(x0 + 1).min(w);
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = (y * w + x) * 4;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += u64::from(rgba[at + c]);
                    }
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(sum.iter().map(|total| ((total + count / 2) / count) as u8));
        }
    }
    (new_w, new_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(session: &mut Session, w: u32, h: u32, formats: &[u32]) -> SessionAction {
        session.on_session(SessionEvent::BufferSize {
            width: w,
            height: h,
        });
        for f in formats {
            session.on_session(SessionEvent::ShmFormat(*f));
        }
        session.on_session(SessionEvent::Dmabuf);
        session.on_session(SessionEvent::Done)
    }

    #[test]
    fn the_first_batch_picks_the_best_shm_format() {
        let mut s = Session::new();
        let action = batch(&mut s, 64, 32, &[1, 0x3432_4258, 0, 99]);
        assert_eq!(
            action,
            SessionAction::NewBuffer(Constraints {
                width: 64,
                height: 32,
                format: ShmFormat::Argb8888
            })
        );
        assert_eq!(s.constraints().unwrap().bytes(), 64 * 32 * 4);
    }

    #[test]
    fn only_dmabuf_is_unsupported() {
        let mut s = Session::new();
        // dmabuf events and a shm format of another layout (rgb565 = 0x36314752): no use.
        s.on_session(SessionEvent::BufferSize {
            width: 8,
            height: 8,
        });
        s.on_session(SessionEvent::ShmFormat(0x3631_4752));
        assert_eq!(s.on_session(SessionEvent::Done), SessionAction::Unsupported);
        assert_eq!(s.request_frame(), FrameRequest::Busy);
        let mut s = Session::new();
        s.on_session(SessionEvent::BufferSize {
            width: 8,
            height: 8,
        });
        s.on_session(SessionEvent::Dmabuf);
        assert_eq!(s.on_session(SessionEvent::Done), SessionAction::Unsupported);
    }

    #[test]
    fn a_size_missing_or_too_big_is_a_bad_size() {
        let mut s = Session::new();
        s.on_session(SessionEvent::ShmFormat(0));
        assert_eq!(s.on_session(SessionEvent::Done), SessionAction::BadSize);
        let mut s = Session::new();
        assert_eq!(batch(&mut s, 0, 10, &[0]), SessionAction::BadSize);
        let mut s = Session::new();
        assert_eq!(batch(&mut s, 20_000, 20_000, &[0]), SessionAction::BadSize);
        let mut s = Session::new();
        assert_eq!(
            batch(&mut s, u32::MAX, u32::MAX, &[0]),
            SessionAction::BadSize
        );
    }

    #[test]
    fn a_repeat_of_the_constraints_makes_no_new_buffer() {
        let mut s = Session::new();
        assert!(matches!(
            batch(&mut s, 4, 4, &[0]),
            SessionAction::NewBuffer(_)
        ));
        assert_eq!(batch(&mut s, 4, 4, &[0]), SessionAction::None);
        // A new size does.
        assert!(matches!(
            batch(&mut s, 5, 4, &[0]),
            SessionAction::NewBuffer(Constraints { width: 5, .. })
        ));
    }

    #[test]
    fn one_frame_at_a_time_and_none_before_the_constraints() {
        let mut s = Session::new();
        assert_eq!(s.request_frame(), FrameRequest::Busy);
        batch(&mut s, 4, 4, &[0]);
        assert_eq!(s.request_frame(), FrameRequest::Create);
        assert_eq!(s.request_frame(), FrameRequest::Busy);
        s.on_transform(3);
        assert_eq!(s.on_ready(), FrameOutcome::Ready { transform: 3 });
        assert_eq!(s.request_frame(), FrameRequest::Create);
        // The transform does not carry over to the next frame.
        assert_eq!(s.on_ready(), FrameOutcome::Ready { transform: 0 });
    }

    #[test]
    fn events_of_no_frame_are_ignored() {
        let mut s = Session::new();
        batch(&mut s, 4, 4, &[0]);
        assert_eq!(s.on_ready(), FrameOutcome::Pending);
        assert_eq!(s.on_failed(0), FrameOutcome::Pending);
        s.on_transform(2);
        assert_eq!(s.request_frame(), FrameRequest::Create);
        assert_eq!(s.on_ready(), FrameOutcome::Ready { transform: 0 });
    }

    #[test]
    fn buffer_constraints_failure_waits_for_the_next_batch() {
        let mut s = Session::new();
        batch(&mut s, 4, 4, &[0]);
        assert_eq!(s.request_frame(), FrameRequest::Create);
        assert_eq!(
            s.on_failed(1),
            FrameOutcome::Failed(FrameFailure::BufferConstraints)
        );
        assert_eq!(s.request_frame(), FrameRequest::Busy);
        // The new batch is the same size: still a new settle, so the buffer is made again.
        assert!(matches!(
            batch(&mut s, 4, 4, &[0]),
            SessionAction::NewBuffer(_)
        ));
        assert_eq!(s.request_frame(), FrameRequest::Create);
    }

    #[test]
    fn an_unknown_failure_may_be_retried_and_stopped_ends() {
        let mut s = Session::new();
        batch(&mut s, 4, 4, &[0]);
        s.request_frame();
        assert_eq!(s.on_failed(0), FrameOutcome::Failed(FrameFailure::Unknown));
        assert_eq!(s.request_frame(), FrameRequest::Create);
        assert_eq!(s.on_failed(2), FrameOutcome::Failed(FrameFailure::Stopped));
        assert!(s.stopped());
        assert_eq!(s.request_frame(), FrameRequest::Ended);
    }

    #[test]
    fn stopped_ends_the_session_and_later_events_do_nothing() {
        let mut s = Session::new();
        batch(&mut s, 4, 4, &[0]);
        s.request_frame();
        assert_eq!(s.on_session(SessionEvent::Stopped), SessionAction::Stopped);
        assert!(!s.in_flight());
        assert_eq!(s.on_session(SessionEvent::Done), SessionAction::None);
        assert_eq!(s.request_frame(), FrameRequest::Ended);
        assert_eq!(s.on_ready(), FrameOutcome::Pending);
    }

    #[test]
    fn each_format_converts_to_rgba() {
        // One pixel, bytes in memory order.
        let argb = [10, 20, 30, 40]; // B G R A
        assert_eq!(
            to_rgba(ShmFormat::Argb8888, &argb, 1, 1, 4).unwrap(),
            [30, 20, 10, 40]
        );
        assert_eq!(
            to_rgba(ShmFormat::Xrgb8888, &argb, 1, 1, 4).unwrap(),
            [30, 20, 10, 255]
        );
        assert_eq!(
            to_rgba(ShmFormat::Abgr8888, &argb, 1, 1, 4).unwrap(),
            [10, 20, 30, 40]
        );
        assert_eq!(
            to_rgba(ShmFormat::Xbgr8888, &argb, 1, 1, 4).unwrap(),
            [10, 20, 30, 255]
        );
    }

    #[test]
    fn the_stride_padding_is_skipped() {
        // 2 x 2, stride 12 (4 bytes of padding per row).
        let mut data = vec![0xEEu8; 24];
        data[0..8].copy_from_slice(&[1, 2, 3, 255, 4, 5, 6, 255]);
        data[12..20].copy_from_slice(&[7, 8, 9, 255, 10, 11, 12, 255]);
        let out = to_rgba(ShmFormat::Argb8888, &data, 2, 2, 12).unwrap();
        assert_eq!(
            out,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
    }

    #[test]
    fn numbers_that_do_not_fit_the_data_give_nothing() {
        let data = [0u8; 16];
        assert!(to_rgba(ShmFormat::Argb8888, &data, 2, 2, 8).is_some());
        assert!(
            to_rgba(ShmFormat::Argb8888, &data, 2, 3, 8).is_none(),
            "short data"
        );
        assert!(
            to_rgba(ShmFormat::Argb8888, &data, 2, 2, 4).is_none(),
            "stride under a row"
        );
        assert!(to_rgba(ShmFormat::Argb8888, &data, 0, 2, 8).is_none());
        assert!(to_rgba(ShmFormat::Argb8888, &data, 2, 0, 8).is_none());
        assert!(to_rgba(ShmFormat::Argb8888, &data, u32::MAX, u32::MAX, usize::MAX).is_none());
        assert!(to_rgba(ShmFormat::Argb8888, &data, 1 << 15, 1 << 15, 1 << 17).is_none());
    }

    #[test]
    fn the_wire_codes_round_trip() {
        for f in [
            ShmFormat::Argb8888,
            ShmFormat::Xrgb8888,
            ShmFormat::Abgr8888,
            ShmFormat::Xbgr8888,
        ] {
            assert_eq!(ShmFormat::from_wire(f.to_wire()), Some(f));
        }
        assert_eq!(ShmFormat::from_wire(7), None);
    }

    // A 3 x 2 upright picture, one distinct pixel each, numbered 1..=6 in the red byte:
    //   1 2 3
    //   4 5 6
    fn picture() -> Vec<u8> {
        (1u8..=6).flat_map(|n| [n, 0, 0, 255]).collect()
    }

    fn reds(rgba: &[u8]) -> Vec<u8> {
        rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect()
    }

    #[test]
    fn normal_leaves_the_picture() {
        let (w, h, out) = upright(picture(), 3, 2, 0);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        // An unknown transform is normal.
        let (w, h, out) = upright(picture(), 3, 2, 42);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn a_buffer_rotated_ccw_is_turned_back() {
        // The buffer of the upright picture rotated 90 degrees CCW is 2 wide and 3 high:
        //   3 6
        //   2 5
        //   1 4
        let buffer: Vec<u8> = [3u8, 6, 2, 5, 1, 4]
            .iter()
            .flat_map(|n| [*n, 0, 0, 255])
            .collect();
        let (w, h, out) = upright(buffer, 2, 3, 1);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn a_half_turn_and_a_flip() {
        let rotated: Vec<u8> = [6u8, 5, 4, 3, 2, 1]
            .iter()
            .flat_map(|n| [*n, 0, 0, 255])
            .collect();
        let (w, h, out) = upright(rotated, 3, 2, 2);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        // Flipped (transform 4): the buffer is the picture mirrored left to right.
        let mirrored: Vec<u8> = [3u8, 2, 1, 6, 5, 4]
            .iter()
            .flat_map(|n| [*n, 0, 0, 255])
            .collect();
        let (w, h, out) = upright(mirrored, 3, 2, 4);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn every_transform_keeps_the_pixels_and_swaps_the_sides_for_quarter_turns() {
        for t in 0..8u32 {
            let (w, h, out) = upright(picture(), 3, 2, t);
            let mut sorted = reds(&out);
            sorted.sort_unstable();
            assert_eq!(sorted, vec![1, 2, 3, 4, 5, 6], "transform {t}");
            if t % 2 == 1 {
                assert_eq!((w, h), (2, 3), "transform {t}");
            } else {
                assert_eq!((w, h), (3, 2), "transform {t}");
            }
        }
    }

    #[test]
    fn the_270_turn_and_its_flip_are_each_others_mirror() {
        // 270 CCW = 90 CW: the buffer of the picture is 2 x 3:
        //   4 1
        //   5 2
        //   6 3
        let buffer: Vec<u8> = [4u8, 1, 5, 2, 6, 3]
            .iter()
            .flat_map(|n| [*n, 0, 0, 255])
            .collect();
        let (w, h, out) = upright(buffer, 2, 3, 3);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        // flipped-270: the same, mirrored first (so 3 2 1 / 6 5 4 rotated 90 CW):
        //   6 3
        //   5 2
        //   4 1
        let buffer: Vec<u8> = [6u8, 3, 5, 2, 4, 1]
            .iter()
            .flat_map(|n| [*n, 0, 0, 255])
            .collect();
        let (w, h, out) = upright(buffer, 2, 3, 7);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
    }

    #[test]
    fn a_picture_that_fits_is_left_alone_and_zero_means_no_limit() {
        let (w, h, out) = fit(picture(), 3, 2, 3, 2);
        assert_eq!((w, h, reds(&out)), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        let (w, h, _) = fit(picture(), 3, 2, 0, 0);
        assert_eq!((w, h), (3, 2));
        let (w, h, _) = fit(picture(), 3, 2, 100, 0);
        assert_eq!((w, h), (3, 2));
    }

    #[test]
    fn fit_keeps_the_aspect_ratio_and_never_scales_up() {
        let big: Vec<u8> = (0..40 * 20).flat_map(|_| [10, 20, 30, 255]).collect();
        let (w, h, out) = fit(big.clone(), 40, 20, 10, 10);
        assert_eq!((w, h), (10, 5));
        assert_eq!(out.len(), 10 * 5 * 4);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [10, 20, 30, 255])
        );
        let (w, h, _) = fit(big, 40, 20, 1000, 5);
        assert_eq!((w, h), (10, 5));
        // A thin picture keeps at least one pixel on each side.
        let thin: Vec<u8> = (0..100).flat_map(|_| [0, 0, 0, 255]).collect();
        let (w, h, _) = fit(thin, 100, 1, 10, 10);
        assert_eq!((w, h), (10, 1));
    }

    #[test]
    fn fit_averages_the_pixels_it_merges() {
        // 2 x 1: black and white, scaled to 1 x 1 is the mean.
        let two = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let (w, h, out) = fit(two, 2, 1, 1, 1);
        assert_eq!((w, h), (1, 1));
        assert_eq!(out, vec![128, 128, 128, 255]);
    }
}
