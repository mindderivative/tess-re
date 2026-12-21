//! The password's way in: one frame, `u32 length (little endian)` then that many bytes, read from
//! the socket the locker's engine writes to.
//!
//! The frame is refused when its length is 0 or more than [`MAX_PASSWORD`], when it holds a NUL
//! byte (PAM would see a prefix of it), or when it does not arrive whole. The helper blocks with
//! no deadline until the first byte (a helper is started before anyone types); after it, the rest
//! has [`FRAME_DEADLINE`].

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::sys::{MAX_PASSWORD, SecretBuffer, wipe};

/// How long the rest of a frame may take once its first byte arrived.
pub const FRAME_DEADLINE: Duration = Duration::from_secs(5);

/// Where bytes come from. A read with a `timeout` of `None` blocks; a timeout that runs out is
/// `ErrorKind::TimedOut` (or `WouldBlock`).
pub trait ByteSource {
    fn read(&mut self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize>;
}

impl ByteSource for UnixStream {
    fn read(&mut self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize> {
        self.set_read_timeout(timeout)?;
        loop {
            match Read::read(self, buf) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
    }
}

/// Why no password was read.
#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The length is 0.
    Empty,
    /// The length is more than [`MAX_PASSWORD`].
    TooLong,
    /// A NUL byte in the password.
    Nul,
    /// The writer closed before the frame was whole (or before it started).
    Eof,
    /// The rest of the frame did not come in [`FRAME_DEADLINE`].
    TimedOut,
    Io(io::ErrorKind),
}

fn fill(
    source: &mut dyn ByteSource,
    buf: &mut [u8],
    started: &mut Option<Instant>,
) -> Result<(), FrameError> {
    let mut got = 0;
    while got < buf.len() {
        let timeout = match *started {
            None => None,
            Some(at) => {
                let left = FRAME_DEADLINE.saturating_sub(at.elapsed());
                if left.is_zero() {
                    return Err(FrameError::TimedOut);
                }
                Some(left)
            }
        };
        match source.read(&mut buf[got..], timeout) {
            Ok(0) => return Err(FrameError::Eof),
            Ok(n) => {
                got += n;
                started.get_or_insert_with(Instant::now);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(FrameError::TimedOut);
            }
            Err(error) => return Err(FrameError::Io(error.kind())),
        }
    }
    Ok(())
}

/// Reads one frame into `password` and returns its length. On any error the buffer is wiped.
pub fn read_frame(
    source: &mut dyn ByteSource,
    password: &mut SecretBuffer,
) -> Result<usize, FrameError> {
    let result = read_frame_inner(source, password);
    if result.is_err() {
        password.wipe();
    }
    result
}

fn read_frame_inner(
    source: &mut dyn ByteSource,
    password: &mut SecretBuffer,
) -> Result<usize, FrameError> {
    let mut started = None;
    let mut header = [0u8; 4];
    fill(source, &mut header, &mut started)?;
    let length = u32::from_le_bytes(header) as usize;
    if length == 0 {
        return Err(FrameError::Empty);
    }
    if length > MAX_PASSWORD {
        return Err(FrameError::TooLong);
    }
    let body = &mut password.spare()[..length];
    let filled = fill(source, body, &mut started);
    if filled.is_err() {
        wipe(body);
        return filled.map(|()| 0);
    }
    if body.contains(&0) {
        wipe(body);
        return Err(FrameError::Nul);
    }
    password.set_len(length);
    Ok(length)
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::collections::VecDeque;

    /// What a scripted source returns for one `read`.
    pub enum Step {
        /// At most these bytes (fewer if the caller's buffer is smaller).
        Bytes(Vec<u8>),
        TimedOut,
        Error(io::ErrorKind),
    }

    /// A source that returns its steps in order, then EOF.
    pub struct Scripted {
        pub steps: VecDeque<Step>,
        pub timeouts_seen: Vec<Option<Duration>>,
    }

    impl Scripted {
        pub fn new(steps: Vec<Step>) -> Self {
            Self {
                steps: steps.into(),
                timeouts_seen: Vec::new(),
            }
        }

        /// A whole frame in one piece.
        pub fn frame(password: &[u8]) -> Self {
            let mut bytes = (password.len() as u32).to_le_bytes().to_vec();
            bytes.extend_from_slice(password);
            Self::new(vec![Step::Bytes(bytes)])
        }
    }

    impl ByteSource for Scripted {
        fn read(&mut self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize> {
            self.timeouts_seen.push(timeout);
            match self.steps.pop_front() {
                None => Ok(0),
                Some(Step::TimedOut) => Err(io::ErrorKind::TimedOut.into()),
                Some(Step::Error(kind)) => Err(kind.into()),
                Some(Step::Bytes(mut bytes)) => {
                    let take = bytes.len().min(buf.len());
                    buf[..take].copy_from_slice(&bytes[..take]);
                    if take < bytes.len() {
                        self.steps.push_front(Step::Bytes(bytes.split_off(take)));
                    }
                    Ok(take)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Scripted, Step};
    use super::*;

    fn read(source: &mut Scripted) -> (Result<usize, FrameError>, SecretBuffer) {
        let mut buffer = SecretBuffer::new().expect("a page");
        let result = read_frame(source, &mut buffer);
        (result, buffer)
    }

    #[test]
    fn a_whole_frame_is_the_password() {
        let (result, buffer) = read(&mut Scripted::frame(b"correct horse"));
        assert_eq!(result, Ok(13));
        assert_eq!(buffer.bytes(), b"correct horse");
    }

    #[test]
    fn a_frame_of_exactly_the_limit_is_taken() {
        let password = vec![b'x'; MAX_PASSWORD];
        let (result, buffer) = read(&mut Scripted::frame(&password));
        assert_eq!(result, Ok(MAX_PASSWORD));
        assert_eq!(buffer.bytes(), &password[..]);
    }

    #[test]
    fn a_frame_one_over_the_limit_is_refused_before_its_body_is_read() {
        let mut source = Scripted::new(vec![Step::Bytes(
            ((MAX_PASSWORD as u32) + 1).to_le_bytes().to_vec(),
        )]);
        let (result, _) = read(&mut source);
        assert_eq!(result, Err(FrameError::TooLong));
        assert!(
            source.steps.is_empty(),
            "nothing beyond the header was asked for"
        );
        assert_eq!(source.timeouts_seen.len(), 1);
    }

    #[test]
    fn a_zero_length_frame_is_refused() {
        let (result, _) = read(&mut Scripted::frame(b""));
        assert_eq!(result, Err(FrameError::Empty));
    }

    #[test]
    fn a_nul_byte_anywhere_is_refused_and_the_buffer_wiped() {
        for password in [&b"\0abc"[..], b"ab\0c", b"abc\0"] {
            let (result, buffer) = read(&mut Scripted::frame(password));
            assert_eq!(result, Err(FrameError::Nul));
            assert!(buffer.backing().iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn a_frame_in_one_byte_pieces_is_assembled() {
        let mut bytes = 3u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"abc");
        let steps = bytes.iter().map(|b| Step::Bytes(vec![*b])).collect();
        let (result, buffer) = read(&mut Scripted::new(steps));
        assert_eq!(result, Ok(3));
        assert_eq!(buffer.bytes(), b"abc");
    }

    #[test]
    fn a_short_header_or_body_is_a_failure_not_a_shorter_password() {
        let (result, _) = read(&mut Scripted::new(vec![Step::Bytes(vec![3, 0])]));
        assert_eq!(result, Err(FrameError::Eof));
        let mut bytes = 5u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"ab");
        let (result, buffer) = read(&mut Scripted::new(vec![Step::Bytes(bytes)]));
        assert_eq!(result, Err(FrameError::Eof));
        assert!(
            buffer.backing().iter().all(|b| *b == 0),
            "a partial password is wiped"
        );
    }

    #[test]
    fn nothing_at_all_is_eof() {
        let (result, _) = read(&mut Scripted::new(vec![]));
        assert_eq!(result, Err(FrameError::Eof));
    }

    #[test]
    fn the_first_byte_is_waited_for_without_a_deadline_and_the_rest_with_one() {
        let mut bytes = 2u32.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"ok");
        let steps = bytes.iter().map(|b| Step::Bytes(vec![*b])).collect();
        let mut source = Scripted::new(steps);
        let (result, _) = read(&mut source);
        assert_eq!(result, Ok(2));
        assert_eq!(
            source.timeouts_seen[0], None,
            "no deadline before the first byte"
        );
        assert!(
            source.timeouts_seen[1..]
                .iter()
                .all(|t| t.is_some_and(|d| d <= FRAME_DEADLINE))
        );
    }

    #[test]
    fn a_stall_after_the_first_byte_times_out() {
        let steps = vec![Step::Bytes(vec![4]), Step::TimedOut];
        let (result, _) = read(&mut Scripted::new(steps));
        assert_eq!(result, Err(FrameError::TimedOut));
    }

    #[test]
    fn a_read_error_is_reported_with_its_kind() {
        let (result, _) = read(&mut Scripted::new(vec![Step::Error(
            io::ErrorKind::ConnectionReset,
        )]));
        assert_eq!(result, Err(FrameError::Io(io::ErrorKind::ConnectionReset)));
    }

    #[test]
    fn a_real_socket_pair_carries_a_frame_and_a_closed_peer_is_eof() {
        use std::io::Write;
        let (mut writer, mut reader) = UnixStream::pair().expect("a socket pair");
        let mut frame = 4u32.to_le_bytes().to_vec();
        frame.extend_from_slice(b"pass");
        writer.write_all(&frame).expect("write");
        drop(writer);
        let mut buffer = SecretBuffer::new().expect("a page");
        assert_eq!(read_frame(&mut reader, &mut buffer), Ok(4));
        assert_eq!(buffer.bytes(), b"pass");
        assert_eq!(read_frame(&mut reader, &mut buffer), Err(FrameError::Eof));
    }
}
