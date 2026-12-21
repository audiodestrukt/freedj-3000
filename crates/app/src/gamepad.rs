//! A handheld's buttons as the deck's keys (the R36-class handhelds: D-pad,
//! A/B/X/Y, L1/R1/L2/R2, SELECT/START, stick clicks; no keyboard, no touch).
//!
//! The backend (SDL's game-controller layer, which knows each pad's layout
//! from its mapping database) reports buttons by their standard names; here
//! each becomes the desktop key that does the same thing, so a button and its
//! key can never drift apart.  Two contexts:
//!
//! | button | playing screen | list screens (BROWSE, MENU, …) |
//! |---|---|---|
//! | A | CUE (held = preview) | load / enter |
//! | B | PLAY / PAUSE | back |
//! | X | BROWSE (SELECT held: 4-beat loop) | BROWSE (toggle off) |
//! | Y | SYNC (SELECT held: RELOOP / EXIT) | SOURCE |
//! | D-pad ▲ / ▼ | tempo ±1 % | move the cursor |
//! | D-pad ◀ / ▶ | jog nudge | back / enter |
//! | L1 | multi deck: next layer (SELECT held: the one before) | |
//! | R1 | BEAT JUMP ▶ (SELECT held: the value) | |
//! | L2 / R2 | memory CALL ◀ / ▶ (SELECT held: LOOP IN / LOOP OUT) | |
//! | L3 (click the jog stick) | BEAT JUMP ◀ | |
//! | R3 | zoom in (SELECT held: out) | |
//! | SELECT | held = SHIFT | |
//! | START | MENU; SELECT + START quits | |
//! | left stick ◀▶ | jog: bend (playing) / scrub (paused) | |
//! | right stick ▲▼ | zoom in / out (held: steps on) | |

use winit::keyboard::KeyCode;

/// Full tilt while playing: this much on top of the pitch fader's speed
/// (a firm push on a CDJ wheel).
pub const STICK_BEND: f32 = 0.08;
/// Full tilt while paused: seconds of track scrubbed per second.
pub const STICK_SCRUB_S: f32 = 1.0;
/// Stick travel ignored around the centre (a worn stick rests off zero).
const DEAD_ZONE: f32 = 0.15;
/// The right stick zooms once pushed this far up or down…
pub const ZOOM_TILT: f32 = 0.5;
/// …and steps again this often while held.
pub const ZOOM_REPEAT: std::time::Duration = std::time::Duration::from_millis(220);

/// The stick past its dead zone, rescaled so the edge of the zone is 0 and
/// full tilt still 1.
pub fn dead_zone(x: f32) -> f32 {
    let a = x.abs();
    if a <= DEAD_ZONE { 0.0 } else { x.signum() * ((a - DEAD_ZONE) / (1.0 - DEAD_ZONE)).min(1.0) }
}

/// A pad button by its standard (Xbox-layout) name; the backend maps the
/// physical pad onto these.  On the R36 family A is the right-hand face
/// button and B the bottom one, as SDL's database lays them out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    A, B, X, Y,
    Up, Down, Left, Right,
    L1, R1, L2, R2, L3, R3,
    Select, Start, Guide,
}

/// What a button means: a key (both edges pass through, so CUE stays
/// momentary), or quit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Key(KeyCode), Quit, Flip, FlipBack, Nothing }

/// The key a button stands for.  `list` = a list screen has the deck (the
/// D-pad and B navigate); `select_held` = SELECT is down (START then quits).
pub fn action(b: Button, list: bool, select_held: bool) -> Action {
    use Button as P;
    use KeyCode as K;
    let k = match b {
        P::Start if select_held => return Action::Quit,
        P::Guide  => return Action::Quit,
        // Loops: SELECT + L2 / R2 = LOOP IN / OUT, SELECT + Y = RELOOP/EXIT,
        // SELECT + X = a 4-beat loop (the keyboard's 1-4).
        P::L2 if select_held && !list => K::Digit1,
        P::R2 if select_held && !list => K::Digit2,
        P::Y  if select_held && !list => K::Digit3,
        P::X  if select_held && !list => K::Digit4,
        P::A      => K::Enter,
        P::B      => if list { K::Backspace } else { K::Space },
        P::X      => K::KeyB,
        P::Y      => if list { K::KeyO } else { K::KeyY },
        P::Up     => if list { K::ArrowUp }   else { K::Equal },
        P::Down   => if list { K::ArrowDown } else { K::Minus },
        // In a list left / right are BACK / LOAD, and in MENU they step the
        // highlighted value back / on (the deck decides: the arrow keys).
        P::Left   => if list { K::ArrowLeft }  else { K::Comma },
        P::Right  => if list { K::ArrowRight } else { K::Period },
        P::L1 if select_held => return Action::FlipBack,
        P::L1     => return Action::Flip,
        P::R1     => K::KeyE,
        P::L2     => K::BracketLeft,
        P::R2     => K::BracketRight,
        P::L3     => K::KeyW,
        P::R3 if select_held => K::KeyX,
        P::R3     => K::KeyZ,
        P::Select => K::ShiftLeft,
        P::Start  => K::KeyU,
    };
    Action::Key(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dpad_navigates_lists_and_bends_tempo_when_playing() {
        assert_eq!(action(Button::Down, true, false), Action::Key(KeyCode::ArrowDown));
        assert_eq!(action(Button::Down, false, false), Action::Key(KeyCode::Minus));
        assert_eq!(action(Button::B, true, false), Action::Key(KeyCode::Backspace));
        // Left / right: BACK / LOAD in a list, a value back / on in MENU.
        assert_eq!(action(Button::Left, true, false), Action::Key(KeyCode::ArrowLeft));
        assert_eq!(action(Button::Right, true, false), Action::Key(KeyCode::ArrowRight));
        assert_eq!(action(Button::Left, false, false), Action::Key(KeyCode::Comma));
        assert_eq!(action(Button::B, false, false), Action::Key(KeyCode::Space));
        // No SOURCE button on a handheld: Y is it on the list screens.
        assert_eq!(action(Button::Y, true, false), Action::Key(KeyCode::KeyO));
    }

    #[test]
    fn l1_flips_the_stick_click_jumps_back_and_r3_zooms_both_ways() {
        assert_eq!(action(Button::L1, false, false), Action::Flip);
        assert_eq!(action(Button::L1, false, true), Action::FlipBack);
        assert_eq!(action(Button::L3, false, false), Action::Key(KeyCode::KeyW));
        assert_eq!(action(Button::R1, false, false), Action::Key(KeyCode::KeyE));
        assert_eq!(action(Button::R3, false, false), Action::Key(KeyCode::KeyZ));
        assert_eq!(action(Button::R3, false, true), Action::Key(KeyCode::KeyX));
    }

    #[test]
    fn select_with_the_shoulders_and_face_buttons_loops() {
        assert_eq!(action(Button::L2, false, true), Action::Key(KeyCode::Digit1), "LOOP IN");
        assert_eq!(action(Button::R2, false, true), Action::Key(KeyCode::Digit2), "LOOP OUT");
        assert_eq!(action(Button::Y, false, true), Action::Key(KeyCode::Digit3), "RELOOP/EXIT");
        assert_eq!(action(Button::X, false, true), Action::Key(KeyCode::Digit4), "4-beat loop");
        // Without SELECT they are still memory CALL, SYNC and BROWSE.
        assert_eq!(action(Button::L2, false, false), Action::Key(KeyCode::BracketLeft));
        assert_eq!(action(Button::Y, false, false), Action::Key(KeyCode::KeyY));
        assert_eq!(action(Button::X, false, false), Action::Key(KeyCode::KeyB));
    }

    #[test]
    fn select_and_start_quit_start_alone_is_menu() {
        assert_eq!(action(Button::Start, false, true), Action::Quit);
        assert_eq!(action(Button::Start, false, false), Action::Key(KeyCode::KeyU));
    }
}
