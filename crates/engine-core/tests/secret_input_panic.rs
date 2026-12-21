//! A panic message holds whatever the panicking code formats into it. This test types a sentinel
//! password through the real tree path, then panics with every `Debug` and `Display` the engine
//! offers for the things that touch the password, and reads the message the panic hook saw. (Alone in
//! its file: a panic hook is process wide.)

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use engine_core::secret::{SecretText, SubmitSink};
use engine_core::{InputEvent, Key, NodeKind, PaintProperties, TextFieldState, Tree};
use peniko::Color;
use taffy::prelude::{AvailableSpace, Size, Style, length};

const SENTINEL: &str = "S3NTINEL-pw";

#[test]
fn a_panic_that_formats_everything_never_says_the_password() {
    let mut tree = Tree::new();
    let field = tree.insert(
        NodeKind::TextField(Box::new(TextFieldState::new_secret("Roboto", 400.0, 14.0))),
        Style {
            size: Size {
                width: length(200.0),
                height: length(40.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    let root = tree.insert(
        NodeKind::Container,
        Style {
            size: Size {
                width: length(400.0),
                height: length(300.0),
            },
            ..Default::default()
        },
        PaintProperties::new(Color::from_rgba8(0, 0, 0, 255), 0.0, 1.0),
    );
    tree.add_child(root, field);
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(400.0),
            height: AvailableSpace::Definite(300.0),
        },
    );
    tree.set_focus_to(field);
    // A submit that fails (the reader is gone).
    let (mine, theirs) = UnixStream::pair().unwrap();
    let sink = SubmitSink::from_fd_number(mine.as_raw_fd()).unwrap();
    drop(theirs);
    if let Some(NodeKind::TextField(state)) = tree.get_mut(field).map(|n| &mut n.kind) {
        state.secret.as_deref_mut().unwrap().set_sink(Some(sink));
    }

    let messages = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&messages);
    let previous = take_hook();
    set_hook(Box::new(move |info| {
        seen.lock().unwrap().push(info.to_string());
    }));
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut shown = String::new();
        for c in SENTINEL.chars() {
            let carrier = SecretText::from_char(c);
            shown += &format!("{carrier:?}");
            let outcome = tree.secret_text(carrier, Instant::now());
            shown += &format!("{outcome:?}");
        }
        let held = match &tree.get(field).unwrap().kind {
            NodeKind::TextField(state) => format!("{:?} {:?}", state.secret, state.content),
            _ => unreachable!(),
        };
        let submitted = tree.dispatch(
            root,
            InputEvent::KeyPressed {
                key: Key::Enter,
                shift: false,
            },
            Instant::now(),
        );
        shown += &format!("{held} {submitted:?} {:?}", tree.secret_length(field));
        panic!("everything the engine can say: {shown}");
    }));
    set_hook(previous);
    assert!(result.is_err());
    let messages = messages.lock().unwrap();
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert!(
        message.contains("<secret>") && message.contains("<secret len="),
        "{message}"
    );
    for start in 0..=SENTINEL.len() - 3 {
        let run = &SENTINEL[start..start + 3];
        assert!(
            !message.contains(run),
            "the panic message holds {run:?}: {message}"
        );
    }
}
