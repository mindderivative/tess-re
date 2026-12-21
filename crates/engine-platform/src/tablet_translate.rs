//! New: what a Wayland tablet tool's events mean, with no Wayland in it. `tablet_wayland.rs` feeds
//! each raw `zwp_tablet_tool_v2` event of one tool to a [`ToolTranslator`]; at the tool's `frame`
//! the translator hands back the [`Report`]s to deliver, which become `InputEvent::Tablet`s.
//!
//! **Why a frame.** The protocol sends a tool's changes as separate events (motion, pressure,
//! tilt, a button) and closes each group with `frame`: only then is the state whole. Nothing is
//! reported between frames, and a frame in which nothing changed reports nothing.
//!
//! **Phases.** A frame reports at most one event per transition the tool made, in order:
//!
//! * `proximity_in` when the tool came in range;
//! * `down` and `up` for each change of the tip, from the protocol's `down` and `up` or from the
//!   tip button (`BTN_TOUCH`), whichever arrives; the same change said twice counts once;
//! * `move` when values changed and nothing above was reported (the frame's own transition
//!   already carries the new values);
//! * `up` (if the tip was still down) and `proximity_out` when the tool left range, or was
//!   removed: a stroke always ends with an `up`, even when the compositor never sent one.
//!
//! So a frame is usually one event; a tool that appears with its tip already down (`proximity_in`,
//! `motion`, `down`, `frame`) gives two, `proximity_in` and `down`.
//!
//! **Values.** Pressure and distance arrive as 0 to 65535 and leave as 0 to 1. Tilt is degrees,
//! held to -90 to 90. Rotation is degrees, turned into 0 or more and under 360 (`twist`).
//! Pressure is 0 while the tip is up and distance is 0 while it is down, whatever stale value the
//! compositor last sent. The buttons are `barrel` (`BTN_STYLUS`), `barrel2` (`BTN_STYLUS2`) and
//! `tip` (the tip down); other buttons are ignored. Slider and wheel are not read.
//!
//! **Position.** Surface-local logical coordinates, as the protocol gives them. A tool's first
//! report waits for its first position (the protocol sends one right after `proximity_in`).

use engine_core::{InputEvent, TabletButtons, TabletPhase, TabletTool};

use crate::dnd_wayland::window_position;

/// The input event code of the pen tip touching (`BTN_TOUCH`).
pub(crate) const BTN_TOUCH: u32 = 0x14a;
/// The first barrel button (`BTN_STYLUS`).
pub(crate) const BTN_STYLUS: u32 = 0x14b;
/// The second barrel button (`BTN_STYLUS2`).
pub(crate) const BTN_STYLUS2: u32 = 0x14c;

/// The full scale of the protocol's normalized axes (pressure and distance).
const AXIS_FULL: f64 = 65535.0;

/// The tool a `zwp_tablet_tool_v2.type` value stands for (they are the input event codes
/// `BTN_TOOL_PEN` to `BTN_TOOL_LENS`).
pub(crate) fn tool_of(value: u32) -> Option<TabletTool> {
    Some(match value {
        0x140 => TabletTool::Pen,
        0x141 => TabletTool::Eraser,
        0x142 => TabletTool::Brush,
        0x143 => TabletTool::Pencil,
        0x144 => TabletTool::Airbrush,
        0x145 => TabletTool::Finger,
        0x146 => TabletTool::Mouse,
        0x147 => TabletTool::Lens,
        _ => return None,
    })
}

/// One raw event of a tool, as the protocol states it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ToolEvent {
    /// `type`: what the tool is.
    Type(u32),
    /// `proximity_in`: the tool came in range over the surface with this key.
    ProximityIn {
        surface: usize,
    },
    ProximityOut,
    Down,
    Up,
    /// `motion`: surface-local logical coordinates.
    Motion {
        x: f64,
        y: f64,
    },
    /// `pressure`, 0 to 65535.
    Pressure(u32),
    /// `distance`, 0 to 65535.
    Distance(u32),
    /// `tilt`, degrees.
    Tilt {
        x: f64,
        y: f64,
    },
    /// `rotation`, degrees.
    Rotation(f64),
    /// `button`: an input event code and whether it is held.
    Button {
        code: u32,
        pressed: bool,
    },
    /// `frame`: the changes so far are complete.
    Frame,
    /// `removed`: the tool is gone for good.
    Removed,
}

/// One report to deliver: what `InputEvent::Tablet` carries, with the position still in the
/// surface's logical coordinates and the surface it is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Report {
    /// The key of the `wl_surface` (the address of its proxy; see `dnd_wayland::surface_key`).
    pub surface: usize,
    /// Surface-local logical coordinates.
    pub at: (f64, f64),
    pub pressure: f64,
    pub tilt_x: f64,
    pub tilt_y: f64,
    pub distance: f64,
    pub twist: f64,
    pub tool: TabletTool,
    pub buttons: TabletButtons,
    pub phase: TabletPhase,
}

impl Report {
    /// The input event for a surface at `scale`: the position in window pixels, as a pointer's is
    /// (the Python side divides by the same scale).
    pub(crate) fn into_input(self, scale: f64) -> InputEvent {
        InputEvent::Tablet {
            position: window_position(self.at, scale),
            pressure: self.pressure,
            tilt_x: self.tilt_x,
            tilt_y: self.tilt_y,
            distance: self.distance,
            twist: self.twist,
            tool: self.tool,
            buttons: self.buttons,
            phase: self.phase,
        }
    }
}

/// The state of one tablet tool and the changes since its last frame.
#[derive(Debug)]
pub(crate) struct ToolTranslator {
    tool: TabletTool,
    /// A `proximity_in` since the last frame: the surface.
    entering: Option<usize>,
    /// A `proximity_out` since the last frame.
    leaving: bool,
    /// The tip's changes since the last frame, in order (each differs from the one before).
    tip_changes: Vec<bool>,
    /// Whether a value changed since the last frame.
    dirty: bool,
    /// The tip as the protocol last said it.
    tip: bool,
    at: Option<(f64, f64)>,
    pressure: u32,
    distance: u32,
    tilt: (f64, f64),
    rotation: f64,
    barrel: bool,
    barrel2: bool,
    /// The surface the app has been told this tool is over (`proximity_in` reported, no
    /// `proximity_out` yet) and whether it has been told the tip is down.
    announced: Option<usize>,
    announced_tip: bool,
}

impl Default for ToolTranslator {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolTranslator {
    /// A tool that is a pen until the compositor says otherwise.
    pub(crate) fn new() -> Self {
        Self {
            tool: TabletTool::Pen,
            entering: None,
            leaving: false,
            tip_changes: Vec::new(),
            dirty: false,
            tip: false,
            at: None,
            pressure: 0,
            distance: 0,
            tilt: (0.0, 0.0),
            rotation: 0.0,
            barrel: false,
            barrel2: false,
            announced: None,
            announced_tip: false,
        }
    }

    /// Takes one raw event; returns what is to be delivered (only `Frame` and `Removed` ever
    /// return anything).
    pub(crate) fn feed(&mut self, event: ToolEvent) -> Vec<Report> {
        match event {
            ToolEvent::Type(value) => {
                if let Some(tool) = tool_of(value) {
                    self.tool = tool;
                }
            }
            ToolEvent::ProximityIn { surface } => {
                self.entering = Some(surface);
                self.leaving = false;
            }
            ToolEvent::ProximityOut => self.leaving = true,
            ToolEvent::Down => self.set_tip(true),
            ToolEvent::Up => self.set_tip(false),
            ToolEvent::Motion { x, y } => {
                if self.at != Some((x, y)) {
                    self.at = Some((x, y));
                    self.dirty = true;
                }
            }
            ToolEvent::Pressure(value) => {
                if self.pressure != value {
                    self.pressure = value;
                    self.dirty = true;
                }
            }
            ToolEvent::Distance(value) => {
                if self.distance != value {
                    self.distance = value;
                    self.dirty = true;
                }
            }
            ToolEvent::Tilt { x, y } => {
                if self.tilt != (x, y) {
                    self.tilt = (x, y);
                    self.dirty = true;
                }
            }
            ToolEvent::Rotation(degrees) => {
                if self.rotation != degrees {
                    self.rotation = degrees;
                    self.dirty = true;
                }
            }
            ToolEvent::Button { code, pressed } => match code {
                BTN_TOUCH => self.set_tip(pressed),
                BTN_STYLUS if self.barrel != pressed => {
                    self.barrel = pressed;
                    self.dirty = true;
                }
                BTN_STYLUS2 if self.barrel2 != pressed => {
                    self.barrel2 = pressed;
                    self.dirty = true;
                }
                _ => {}
            },
            ToolEvent::Frame => return self.frame(),
            ToolEvent::Removed => return self.remove(),
        }
        Vec::new()
    }

    fn set_tip(&mut self, down: bool) {
        if self.tip != down {
            self.tip = down;
            self.tip_changes.push(down);
        }
    }

    /// The tool is gone: whatever the app was told is closed, with an `up` first if the tip was
    /// down.
    fn remove(&mut self) -> Vec<Report> {
        let mut out = Vec::new();
        if let Some(surface) = self.announced {
            self.close(surface, &mut out);
        }
        self.forget();
        out
    }

    /// Ends what the app was told about on `surface`: an `up` if the tip is down, then
    /// `proximity_out`.
    fn close(&mut self, surface: usize, out: &mut Vec<Report>) {
        if self.announced_tip {
            self.announced_tip = false;
            out.push(self.report(surface, TabletPhase::Up));
        }
        out.push(self.report(surface, TabletPhase::ProximityOut));
        self.announced = None;
    }

    /// A tool that left range keeps nothing of the stroke: values and position start over.
    fn forget(&mut self) {
        self.entering = None;
        self.leaving = false;
        self.tip_changes.clear();
        self.dirty = false;
        self.tip = false;
        self.at = None;
        self.pressure = 0;
        self.distance = 0;
        self.tilt = (0.0, 0.0);
        self.rotation = 0.0;
        self.barrel = false;
        self.barrel2 = false;
        self.announced = None;
        self.announced_tip = false;
    }

    fn frame(&mut self) -> Vec<Report> {
        let mut out = Vec::new();
        if self.at.is_none() {
            // Nothing can be reported without a position; what happened stays pending (a
            // `proximity_in` waits for its motion), unless the tool is already gone.
            if self.leaving {
                self.forget();
            }
            return out;
        }
        if let Some(surface) = self.entering.take() {
            // An enter while one is open: the protocol sends the out first, a compositor that
            // does not is tolerated by closing the old one here.
            if let Some(old) = self.announced {
                self.close(old, &mut out);
                // The old stay's tip ended with it; only a change in this frame counts for the
                // new one.
                self.tip = self.tip_changes.last().copied().unwrap_or(false);
            }
            self.announced = Some(surface);
            self.announced_tip = false;
            out.push(self.report(surface, TabletPhase::ProximityIn));
        }
        if let Some(surface) = self.announced {
            let mut changes = std::mem::take(&mut self.tip_changes);
            // A tip that is down on arrival (or whose change was said before the tool was
            // announced) is reported too.
            if self.tip != self.announced_tip && changes.last() != Some(&self.tip) {
                changes.push(self.tip);
            }
            for down in changes {
                if down != self.announced_tip {
                    self.announced_tip = down;
                    let phase = if down {
                        TabletPhase::Down
                    } else {
                        TabletPhase::Up
                    };
                    out.push(self.report(surface, phase));
                }
            }
            if self.leaving {
                self.close(surface, &mut out);
            } else if out.is_empty() && self.dirty {
                out.push(self.report(surface, TabletPhase::Move));
            }
        }
        self.tip_changes.clear();
        self.dirty = false;
        if self.leaving {
            self.forget();
        }
        out
    }

    /// The tool's present values as a report in `phase`.
    fn report(&self, surface: usize, phase: TabletPhase) -> Report {
        let touching = self.announced_tip;
        let degrees = |value: f64| {
            if value.is_finite() {
                value.clamp(-90.0, 90.0)
            } else {
                0.0
            }
        };
        let normalized = |raw: u32| (f64::from(raw) / AXIS_FULL).clamp(0.0, 1.0);
        let mut buttons = TabletButtons::NONE;
        if touching {
            buttons = buttons.with(TabletButtons::TIP);
        }
        if self.barrel {
            buttons = buttons.with(TabletButtons::BARREL);
        }
        if self.barrel2 {
            buttons = buttons.with(TabletButtons::BARREL2);
        }
        Report {
            surface,
            at: self.at.unwrap_or((0.0, 0.0)),
            pressure: if touching {
                normalized(self.pressure)
            } else {
                0.0
            },
            tilt_x: degrees(self.tilt.0),
            tilt_y: degrees(self.tilt.1),
            distance: if touching {
                0.0
            } else {
                normalized(self.distance)
            },
            twist: if self.rotation.is_finite() {
                self.rotation.rem_euclid(360.0)
            } else {
                0.0
            },
            tool: self.tool,
            buttons,
            phase,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = 0x1000;
    const T: usize = 0x2000;

    /// Feeds `events` in order; everything they delivered.
    fn run(tool: &mut ToolTranslator, events: &[ToolEvent]) -> Vec<Report> {
        events.iter().flat_map(|event| tool.feed(*event)).collect()
    }

    /// The tool comes in range over `surface` at (10, 20).
    fn enter(tool: &mut ToolTranslator, surface: usize) -> Vec<Report> {
        run(
            tool,
            &[
                ToolEvent::ProximityIn { surface },
                ToolEvent::Motion { x: 10.0, y: 20.0 },
                ToolEvent::Frame,
            ],
        )
    }

    fn phases(reports: &[Report]) -> Vec<TabletPhase> {
        reports.iter().map(|r| r.phase).collect()
    }

    fn button(code: u32, pressed: bool) -> ToolEvent {
        ToolEvent::Button { code, pressed }
    }

    #[test]
    fn tablet_nothing_is_reported_before_the_first_frame() {
        let mut tool = ToolTranslator::new();
        for event in [
            ToolEvent::Type(0x140),
            ToolEvent::ProximityIn { surface: S },
            ToolEvent::Motion { x: 1.0, y: 2.0 },
            ToolEvent::Pressure(100),
            ToolEvent::Tilt { x: 5.0, y: 6.0 },
        ] {
            assert!(tool.feed(event).is_empty());
        }
        let reports = tool.feed(ToolEvent::Frame);
        assert_eq!(phases(&reports), [TabletPhase::ProximityIn]);
    }

    #[test]
    fn tablet_a_frame_with_nothing_changed_reports_nothing() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        assert!(tool.feed(ToolEvent::Frame).is_empty());
        // The same position and pressure again is not a change either.
        tool.feed(ToolEvent::Pressure(0));
        tool.feed(ToolEvent::Motion { x: 10.0, y: 20.0 });
        assert!(tool.feed(ToolEvent::Frame).is_empty());
    }

    #[test]
    fn tablet_a_stroke_has_the_phases_in_order_and_one_event_per_frame() {
        let mut tool = ToolTranslator::new();
        let mut seen = enter(&mut tool, S);
        seen.extend(run(
            &mut tool,
            &[
                ToolEvent::Motion { x: 11.0, y: 21.0 },
                ToolEvent::Frame,
                ToolEvent::Down,
                ToolEvent::Pressure(32768),
                ToolEvent::Frame,
                ToolEvent::Motion { x: 12.0, y: 22.0 },
                ToolEvent::Pressure(65535),
                ToolEvent::Frame,
                ToolEvent::Pressure(0),
                ToolEvent::Up,
                ToolEvent::Frame,
                ToolEvent::ProximityOut,
                ToolEvent::Frame,
            ],
        ));
        assert_eq!(
            phases(&seen),
            [
                TabletPhase::ProximityIn,
                TabletPhase::Move,
                TabletPhase::Down,
                TabletPhase::Move,
                TabletPhase::Up,
                TabletPhase::ProximityOut,
            ]
        );
        assert!(seen.iter().all(|r| r.surface == S));
        assert_eq!(seen[0].at, (10.0, 20.0));
        assert_eq!(seen[3].at, (12.0, 22.0));
    }

    #[test]
    fn tablet_the_protocol_down_and_up_and_the_tip_button_mean_the_same() {
        for (down, up) in [
            (ToolEvent::Down, ToolEvent::Up),
            (button(BTN_TOUCH, true), button(BTN_TOUCH, false)),
        ] {
            let mut tool = ToolTranslator::new();
            enter(&mut tool, S);
            let went_down = run(&mut tool, &[down, ToolEvent::Frame]);
            assert_eq!(phases(&went_down), [TabletPhase::Down]);
            assert!(went_down[0].buttons.contains(TabletButtons::TIP));
            let went_up = run(&mut tool, &[up, ToolEvent::Frame]);
            assert_eq!(phases(&went_up), [TabletPhase::Up]);
            assert!(!went_up[0].buttons.contains(TabletButtons::TIP));
        }
        // Both said in one frame: one `down`.
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        let both = run(
            &mut tool,
            &[ToolEvent::Down, button(BTN_TOUCH, true), ToolEvent::Frame],
        );
        assert_eq!(phases(&both), [TabletPhase::Down]);
    }

    #[test]
    fn tablet_a_tool_that_arrives_touching_reports_enter_then_down() {
        let mut tool = ToolTranslator::new();
        let seen = run(
            &mut tool,
            &[
                ToolEvent::ProximityIn { surface: S },
                ToolEvent::Motion { x: 3.0, y: 4.0 },
                ToolEvent::Down,
                ToolEvent::Pressure(65535),
                ToolEvent::Frame,
            ],
        );
        assert_eq!(phases(&seen), [TabletPhase::ProximityIn, TabletPhase::Down]);
        assert!(!seen[0].buttons.contains(TabletButtons::TIP));
        assert_eq!(seen[1].pressure, 1.0);
    }

    #[test]
    fn tablet_values_are_scaled_and_held_to_their_range() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        run(&mut tool, &[ToolEvent::Down, ToolEvent::Frame]);
        let moved = run(
            &mut tool,
            &[
                ToolEvent::Pressure(32768),
                ToolEvent::Tilt { x: -120.0, y: 45.5 },
                ToolEvent::Rotation(-90.0),
                ToolEvent::Frame,
            ],
        );
        let r = moved[0];
        assert!((r.pressure - 32768.0 / 65535.0).abs() < 1e-12);
        assert_eq!((r.tilt_x, r.tilt_y), (-90.0, 45.5));
        assert_eq!(r.twist, 270.0);
        assert_eq!(r.distance, 0.0, "touching: distance is 0");
        let turned = run(&mut tool, &[ToolEvent::Rotation(725.0), ToolEvent::Frame]);
        assert_eq!(turned[0].twist, 5.0);
        let wild = run(
            &mut tool,
            &[
                ToolEvent::Rotation(f64::NAN),
                ToolEvent::Tilt {
                    x: f64::INFINITY,
                    y: 200.0,
                },
                ToolEvent::Frame,
            ],
        );
        assert_eq!(
            (wild[0].twist, wild[0].tilt_x, wild[0].tilt_y),
            (0.0, 0.0, 90.0)
        );
    }

    #[test]
    fn tablet_hovering_has_no_pressure_and_a_distance() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        let hover = run(
            &mut tool,
            &[
                ToolEvent::Pressure(900),
                ToolEvent::Distance(65535),
                ToolEvent::Frame,
            ],
        );
        assert_eq!(hover[0].phase, TabletPhase::Move);
        assert_eq!(
            hover[0].pressure, 0.0,
            "pressure while the tip is up reads 0"
        );
        assert_eq!(hover[0].distance, 1.0);
        let down = run(&mut tool, &[ToolEvent::Down, ToolEvent::Frame]);
        assert_eq!(down[0].distance, 0.0);
        assert!(down[0].pressure > 0.0);
    }

    #[test]
    fn tablet_tool_types_and_barrel_buttons_are_mapped() {
        for (value, want) in [
            (0x140, TabletTool::Pen),
            (0x141, TabletTool::Eraser),
            (0x142, TabletTool::Brush),
            (0x143, TabletTool::Pencil),
            (0x144, TabletTool::Airbrush),
            (0x145, TabletTool::Finger),
            (0x146, TabletTool::Mouse),
            (0x147, TabletTool::Lens),
        ] {
            let mut tool = ToolTranslator::new();
            tool.feed(ToolEvent::Type(value));
            assert_eq!(enter(&mut tool, S)[0].tool, want, "{value:#x}");
        }
        // An unknown type changes nothing.
        let mut tool = ToolTranslator::new();
        tool.feed(ToolEvent::Type(0x141));
        tool.feed(ToolEvent::Type(0x999));
        assert_eq!(enter(&mut tool, S)[0].tool, TabletTool::Eraser);

        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        let r = run(&mut tool, &[button(BTN_STYLUS, true), ToolEvent::Frame]);
        assert_eq!(r[0].buttons, TabletButtons::BARREL);
        let r = run(&mut tool, &[button(BTN_STYLUS2, true), ToolEvent::Frame]);
        assert_eq!(
            r[0].buttons,
            TabletButtons::BARREL.with(TabletButtons::BARREL2)
        );
        // A button that is none of these changes nothing, so its frame is empty.
        assert!(run(&mut tool, &[button(0x149, true), ToolEvent::Frame]).is_empty());
        let r = run(&mut tool, &[button(BTN_STYLUS, false), ToolEvent::Frame]);
        assert_eq!(r[0].buttons, TabletButtons::BARREL2);
    }

    #[test]
    fn tablet_leaving_range_while_touching_ends_the_stroke_with_an_up() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        run(
            &mut tool,
            &[button(BTN_STYLUS, true), ToolEvent::Down, ToolEvent::Frame],
        );
        // The compositor sends the button release and the proximity out in one frame, no up.
        let out = run(
            &mut tool,
            &[
                button(BTN_STYLUS, false),
                ToolEvent::ProximityOut,
                ToolEvent::Frame,
            ],
        );
        assert_eq!(phases(&out), [TabletPhase::Up, TabletPhase::ProximityOut]);
        assert!(out.iter().all(|r| r.buttons == TabletButtons::NONE));
        // The tool is clean: the next visit starts with an enter and waits for a position.
        assert!(tool.feed(ToolEvent::Pressure(5000)).is_empty());
        assert!(tool.feed(ToolEvent::Frame).is_empty());
        let again = enter(&mut tool, S);
        assert_eq!(phases(&again), [TabletPhase::ProximityIn]);
        assert_eq!(again[0].buttons, TabletButtons::NONE);
        assert_eq!(again[0].pressure, 0.0);
    }

    #[test]
    fn tablet_removing_a_tool_mid_stroke_closes_it() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        run(&mut tool, &[ToolEvent::Down, ToolEvent::Frame]);
        let out = tool.feed(ToolEvent::Removed);
        assert_eq!(phases(&out), [TabletPhase::Up, TabletPhase::ProximityOut]);
        assert!(out.iter().all(|r| r.surface == S));
        // Removed twice, or a tool that was never in range, says nothing.
        assert!(tool.feed(ToolEvent::Removed).is_empty());
        assert!(ToolTranslator::new().feed(ToolEvent::Removed).is_empty());
        // Hovering only: just the out.
        let mut hover = ToolTranslator::new();
        enter(&mut hover, S);
        assert_eq!(
            phases(&hover.feed(ToolEvent::Removed)),
            [TabletPhase::ProximityOut]
        );
    }

    #[test]
    fn tablet_two_tools_keep_their_own_state() {
        let mut pen = ToolTranslator::new();
        let mut eraser = ToolTranslator::new();
        eraser.feed(ToolEvent::Type(0x141));
        enter(&mut pen, S);
        enter(&mut eraser, T);
        let pen_down = run(
            &mut pen,
            &[
                ToolEvent::Down,
                ToolEvent::Pressure(65535),
                ToolEvent::Frame,
            ],
        );
        let eraser_move = run(
            &mut eraser,
            &[ToolEvent::Motion { x: 50.0, y: 60.0 }, ToolEvent::Frame],
        );
        assert_eq!(pen_down[0].tool, TabletTool::Pen);
        assert_eq!(pen_down[0].surface, S);
        assert_eq!(eraser_move[0].tool, TabletTool::Eraser);
        assert_eq!(eraser_move[0].surface, T);
        assert_eq!(eraser_move[0].phase, TabletPhase::Move);
        assert_eq!(eraser_move[0].pressure, 0.0);
        assert!(!eraser_move[0].buttons.contains(TabletButtons::TIP));
    }

    #[test]
    fn tablet_an_enter_on_another_surface_closes_the_first() {
        let mut tool = ToolTranslator::new();
        enter(&mut tool, S);
        run(&mut tool, &[ToolEvent::Down, ToolEvent::Frame]);
        let out = run(
            &mut tool,
            &[
                ToolEvent::ProximityIn { surface: T },
                ToolEvent::Motion { x: 1.0, y: 1.0 },
                ToolEvent::Frame,
            ],
        );
        assert_eq!(
            phases(&out),
            [
                TabletPhase::Up,
                TabletPhase::ProximityOut,
                TabletPhase::ProximityIn
            ]
        );
        assert_eq!(out.iter().map(|r| r.surface).collect::<Vec<_>>(), [S, S, T]);
    }

    #[test]
    fn tablet_events_of_a_tool_that_never_entered_are_dropped() {
        let mut tool = ToolTranslator::new();
        let out = run(
            &mut tool,
            &[
                ToolEvent::Motion { x: 1.0, y: 1.0 },
                ToolEvent::Down,
                ToolEvent::Frame,
            ],
        );
        assert!(out.is_empty());
        // A tip change said before the enter's position is known is not lost.
        let mut tool = ToolTranslator::new();
        let out = run(
            &mut tool,
            &[
                ToolEvent::ProximityIn { surface: S },
                ToolEvent::Down,
                ToolEvent::Frame,
                ToolEvent::Motion { x: 1.0, y: 1.0 },
                ToolEvent::Frame,
            ],
        );
        assert_eq!(phases(&out), [TabletPhase::ProximityIn, TabletPhase::Down]);
    }

    #[test]
    fn tablet_a_report_becomes_window_pixels_at_the_surface_scale() {
        let mut tool = ToolTranslator::new();
        let report = enter(&mut tool, S)[0];
        let InputEvent::Tablet {
            position, phase, ..
        } = report.into_input(1.5)
        else {
            panic!("not a tablet event");
        };
        assert_eq!((position.x, position.y), (15.0, 30.0));
        assert_eq!(phase, TabletPhase::ProximityIn);
    }
}
