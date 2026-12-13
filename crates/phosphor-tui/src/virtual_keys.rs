//! The computer keyboard as a MIDI keyboard, while Caps Lock is on.
//!
//! # The layout
//!
//! Two rows, the way most DAWs lay it out:
//!
//! ```text
//!   w e   t y u   o p          black keys
//!  a s d f g h j k l ; '       white keys, C to F
//!  z x  octave down / up
//!  c v  velocity down / up
//! ```
//!
//! Every other printable key is swallowed while the keyboard is on. Caps Lock
//! turns `b` into `B`, and an uppercase letter is a different command to the
//! rest of the app, so a stray key would do something unexpected. Space, Esc,
//! Enter, the arrows and Ctrl combinations still pass through, so the
//! transport stays in reach.
//!
//! # Holding a note
//!
//! A terminal that speaks the kitty keyboard protocol (Ghostty, kitty,
//! WezTerm, iTerm2) can report a key coming back up. The app asks for that
//! while Caps Lock is on (see `App::tick_virtual_keys`), and then a note
//! lasts exactly as long as its key is down — legato and chords included.
//! The protocol is switched off again with Caps Lock, so the rest of the app
//! never sees it.
//!
//! ## Without key-up events
//!
//! Otherwise a terminal sends a keystroke when a key goes down and nothing when it
//! comes back up. A held key is a stream of auto-repeats, the first one after
//! the system's initial repeat delay and the rest at its repeat rate. So a
//! note is held for as long as repeats keep arriving, and let go when they
//! stop. A single tap therefore sounds for about the initial repeat delay.
//!
//! The same key struck again *before* the initial delay can't be a repeat, so
//! it plays the note again. That is what makes fast repeated notes work.
//!
//! # Where Caps Lock comes from
//!
//! On macOS the system is asked directly (`CGEventSourceFlagsState`), so it
//! does not matter what the terminal sends. Elsewhere it is read from the
//! key event's lock state, which only terminals using the kitty keyboard
//! protocol report.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

/// Octaves are numbered so that MIDI note 60 is C4.
/// The lowest octave: `a` is C-1, MIDI note 0.
const MIN_OCTAVE: i8 = -1;
/// The highest: `a` is C9, MIDI note 120. The keys above G9 play nothing.
const MAX_OCTAVE: i8 = 9;
/// Where it starts: `a` is C4, MIDI note 60 (middle C).
const START_OCTAVE: i8 = 4;
/// What `c` and `v` step through.
const VELOCITIES: [u8; 8] = [1, 20, 40, 60, 80, 100, 120, 127];
const START_VELOCITY: u8 = 100;

/// How long past the last expected repeat a note waits before letting go.
/// Covers a frame of polling and a terminal that is a little late.
const SLACK: Duration = Duration::from_millis(90);

/// How far a repeat may land from where the system's settings put it and
/// still count as one. Small, so that a fast second strike is not mistaken
/// for a repeat; events are stamped as they are read, so it need not cover
/// a slow frame.
const JITTER: Duration = Duration::from_millis(30);

/// Semitones above the octave's C, for each key that plays.
fn semitone(c: char) -> Option<u8> {
    Some(match c {
        'a' => 0,
        'w' => 1,
        's' => 2,
        'e' => 3,
        'd' => 4,
        'f' => 5,
        't' => 6,
        'g' => 7,
        'y' => 8,
        'h' => 9,
        'u' => 10,
        'j' => 11,
        'k' => 12,
        'o' => 13,
        'l' => 14,
        'p' => 15,
        ';' => 16,
        '\'' => 17,
        _ => return None,
    })
}

/// A key with Caps Lock or Shift held types a different character. This
/// maps it back to the key it was struck on.
fn base_key(c: char) -> char {
    match c {
        ':' => ';',
        '"' => '\'',
        _ => c.to_ascii_lowercase(),
    }
}

/// One thing for the instrument to hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Note {
    On { note: u8, velocity: u8 },
    Off { note: u8 },
}

/// What happened to a keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The keyboard is off, or the key is not one it takes: the app handles it.
    Pass,
    /// The keyboard took the key. These notes are to be played.
    Played(Vec<Note>),
    /// The keyboard took the key and changed a setting; say so.
    Changed(String),
}

#[derive(Debug, Clone, Copy)]
struct Held {
    key: char,
    note: u8,
    /// When this key was last seen, struck or repeated.
    last: Instant,
    /// Whether auto-repeat has started. Before it has, the next sighting is
    /// due after the initial delay; after, after the repeat interval.
    repeating: bool,
}

/// How the system auto-repeats a held key.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Repeat {
    pub(crate) initial: Duration,
    pub(crate) interval: Duration,
}

impl Repeat {
    /// The system's own settings, read once at startup.
    pub(crate) fn system() -> Self {
        system_repeat().unwrap_or(Self {
            initial: Duration::from_millis(500),
            interval: Duration::from_millis(40),
        })
    }
}

pub(crate) struct VirtualKeys {
    /// Asked whether Caps Lock is on. A field so a test can say.
    caps_lock: fn(KeyEventState) -> bool,
    /// The last answer, so the keyboard can tell when it was switched off.
    on: bool,
    octave: i8,
    velocity: u8,
    repeat: Repeat,
    held: Vec<Held>,
    /// Whether the terminal is reporting key releases. Then a note ends on
    /// its key's release and never on a timer.
    releases: bool,
    /// The status bar's line, kept current as the settings change.
    banner: String,
}

impl VirtualKeys {
    pub(crate) fn new(repeat: Repeat) -> Self {
        let mut keys = Self {
            // A test never reads the real Caps Lock: one left on at the
            // desk would turn every keystroke in the suite into a note.
            caps_lock: if cfg!(test) { |_| false } else { system_caps_lock },
            on: false,
            octave: START_OCTAVE,
            velocity: START_VELOCITY,
            repeat,
            held: Vec::new(),
            releases: false,
            banner: String::new(),
        };
        keys.refresh_banner();
        keys
    }

    /// A keyboard whose Caps Lock is whatever `caps_lock` says.
    #[cfg(test)]
    pub(crate) fn with_caps_lock(repeat: Repeat, caps_lock: fn(KeyEventState) -> bool) -> Self {
        Self { caps_lock, ..Self::new(repeat) }
    }

    /// Whether the keyboard was on when it last looked.
    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    /// Switch between notes that end on a key's release and notes that end
    /// when its auto-repeat stops. Notes already down are let go: they were
    /// started under the other rule and would never end under this one.
    pub(crate) fn set_releases(&mut self, releases: bool) -> Vec<Note> {
        if self.releases == releases {
            return Vec::new();
        }
        self.releases = releases;
        self.refresh_banner();
        self.release_all()
    }

    /// One keystroke — a press, a repeat, or with key releases on, a release.
    /// `typing` is true when a text field has the keys, and then the keyboard
    /// keeps out of the way whatever Caps Lock says.
    pub(crate) fn key(&mut self, key: &KeyEvent, typing: bool, now: Instant) -> Outcome {
        self.on = (self.caps_lock)(key.state);
        // A release always ends its note, even one struck before a text
        // field opened or Caps Lock went off.
        if key.kind == KeyEventKind::Release {
            if let KeyCode::Char(c) = key.code {
                let c = base_key(c);
                if let Some(at) = self.held.iter().position(|h| h.key == c) {
                    let held = self.held.remove(at);
                    return Outcome::Played(vec![Note::Off { note: held.note }]);
                }
            }
            return Outcome::Pass;
        }
        if !self.on || typing {
            return Outcome::Pass;
        }
        // With every key reported, Caps Lock and Shift arrive as keys of
        // their own. They are nobody's business while the keyboard is on.
        if matches!(key.code, KeyCode::CapsLock | KeyCode::Modifier(_)) {
            return Outcome::Played(Vec::new());
        }
        let KeyCode::Char(c) = key.code else { return Outcome::Pass };
        if c == ' ' || key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return Outcome::Pass;
        }
        let c = base_key(c);
        // A key held down repeats. With releases on, the terminal says so,
        // and the note simply carries on. Octave and velocity keys sweep.
        if self.releases && key.kind == KeyEventKind::Repeat && semitone(c).is_some() {
            return Outcome::Played(Vec::new());
        }
        match c {
            'z' => return self.shift_octave(-1),
            'x' => return self.shift_octave(1),
            'c' => return self.shift_velocity(-1),
            'v' => return self.shift_velocity(1),
            _ => {}
        }
        let Some(semi) = semitone(c) else { return Outcome::Played(Vec::new()) };
        let Some(note) = self.note_for(semi) else { return Outcome::Played(Vec::new()) };
        Outcome::Played(self.strike(c, note, now))
    }

    fn note_for(&self, semi: u8) -> Option<u8> {
        let n = (i16::from(self.octave) + 1) * 12 + i16::from(semi);
        u8::try_from(n).ok().filter(|n| *n <= 127)
    }

    fn strike(&mut self, key: char, note: u8, now: Instant) -> Vec<Note> {
        let velocity = self.velocity;
        let releases = self.releases;
        let Some(held) = self.held.iter_mut().find(|h| h.key == key) else {
            self.held.push(Held { key, note, last: now, repeating: false });
            return vec![Note::On { note, velocity }];
        };
        if releases {
            // A press of a key already down: its release went missing.
            // Play it again rather than leave it stuck.
            let old = std::mem::replace(&mut held.note, note);
            held.last = now;
            return vec![Note::Off { note: old }, Note::On { note, velocity }];
        }
        let since = now.saturating_duration_since(held.last);
        // A repeat arrives on the system's clock, give or take the
        // terminal's jitter. Anything off that clock is a finger.
        let is_repeat = if held.repeating {
            // Repeats come every interval. Nobody lifts and strikes a key
            // again inside a couple of them.
            since <= self.repeat.interval * 2 + JITTER
        } else {
            // The first repeat comes after the initial delay. A strike
            // before it is the key played again.
            since + JITTER >= self.repeat.initial
        };
        held.last = now;
        if is_repeat {
            held.repeating = true;
            return Vec::new();
        }
        held.repeating = false;
        let old = std::mem::replace(&mut held.note, note);
        vec![Note::Off { note: old }, Note::On { note, velocity }]
    }

    /// Called every frame: let go of the notes whose keys stopped repeating,
    /// and of every note if Caps Lock went off.
    pub(crate) fn tick(&mut self, now: Instant) -> Vec<Note> {
        // Only macOS can be asked between keystrokes; elsewhere Caps Lock is
        // known only from the last key event.
        if cfg!(target_os = "macos") {
            self.on = (self.caps_lock)(KeyEventState::NONE);
        }
        if !self.on {
            return self.release_all();
        }
        if self.releases {
            return Vec::new();
        }
        let repeat = self.repeat;
        let mut off = Vec::new();
        self.held.retain(|h| {
            let due = if h.repeating { repeat.interval } else { repeat.initial };
            let keep = now.saturating_duration_since(h.last) <= due + SLACK;
            if !keep {
                off.push(Note::Off { note: h.note });
            }
            keep
        });
        off
    }

    pub(crate) fn release_all(&mut self) -> Vec<Note> {
        self.held.drain(..).map(|h| Note::Off { note: h.note }).collect()
    }

    /// Notes already down keep their pitch and let go as usual.
    fn shift_octave(&mut self, by: i8) -> Outcome {
        self.octave = (self.octave + by).clamp(MIN_OCTAVE, MAX_OCTAVE);
        self.refresh_banner();
        Outcome::Changed(format!("keys: {}", self.range()))
    }

    fn shift_velocity(&mut self, by: i8) -> Outcome {
        let at = VELOCITIES.iter().position(|v| *v >= self.velocity).unwrap_or(0);
        let to = at.saturating_add_signed(isize::from(by)).min(VELOCITIES.len() - 1);
        self.velocity = VELOCITIES[to];
        self.refresh_banner();
        Outcome::Changed(format!("keys: velocity {}", self.velocity))
    }

    /// The notes `a` and `'` play, by name.
    fn range(&self) -> String {
        let lo = self.note_for(0).map_or("-".into(), note_name);
        let hi = self.note_for(17).map_or("-".into(), note_name);
        format!("{lo}–{hi}")
    }

    /// The status bar's line while the keyboard is on.
    pub(crate) fn banner(&self) -> &str {
        &self.banner
    }

    fn refresh_banner(&mut self) {
        self.banner = format!(
            "⇪ KEYS {} · vel {} · z/x octave · c/v velocity{} · caps lock off to exit",
            self.range(),
            self.velocity,
            if self.releases { "" } else { " · no key-up: notes end on auto-repeat" }
        );
    }
}

fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[usize::from(n % 12)], i16::from(n / 12) - 1)
}

/// A letter typed with Caps Lock on, as the text field expects it.
///
/// With every key reported, the terminal sends the key itself — `a` — and
/// says separately that Caps Lock is on. A legacy terminal would have sent
/// `A`; this puts it back, so typing a name works the same either way.
pub(crate) fn as_typed(mut key: KeyEvent) -> KeyEvent {
    if let KeyCode::Char(c) = key.code {
        if key.state.contains(KeyEventState::CAPS_LOCK) && c.is_ascii_lowercase() {
            key.code = KeyCode::Char(c.to_ascii_uppercase());
        }
    }
    key
}

/// Caps Lock, from the system on macOS and from the key event elsewhere.
#[cfg(target_os = "macos")]
fn system_caps_lock(_state: KeyEventState) -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state_id: i32) -> u64;
    }
    /// `kCGEventSourceStateHIDSystemState`: the keyboard as the hardware has it.
    const HID_SYSTEM_STATE: i32 = 1;
    /// `kCGEventFlagMaskAlphaShift`: Caps Lock.
    const ALPHA_SHIFT: u64 = 0x0001_0000;
    // SAFETY: a read of the current modifier flags; no pointers, no state.
    unsafe { CGEventSourceFlagsState(HID_SYSTEM_STATE) & ALPHA_SHIFT != 0 }
}

#[cfg(not(target_os = "macos"))]
fn system_caps_lock(state: KeyEventState) -> bool {
    state.contains(KeyEventState::CAPS_LOCK)
}

/// macOS keeps its repeat settings in ticks of 15 ms.
#[cfg(target_os = "macos")]
fn system_repeat() -> Option<Repeat> {
    fn read(key: &str) -> Option<u64> {
        let out = std::process::Command::new("defaults").args(["read", "-g", key]).output().ok()?;
        String::from_utf8(out.stdout).ok()?.trim().parse().ok()
    }
    // macOS's own defaults, for a machine where they were never changed.
    let initial = read("InitialKeyRepeat").unwrap_or(25);
    let interval = read("KeyRepeat").unwrap_or(6);
    Some(Repeat {
        initial: Duration::from_millis(initial * 15),
        interval: Duration::from_millis(interval * 15),
    })
}

#[cfg(not(target_os = "macos"))]
fn system_repeat() -> Option<Repeat> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventKind;

    const REPEAT: Repeat =
        Repeat { initial: Duration::from_millis(375), interval: Duration::from_millis(30) };

    fn on(_: KeyEventState) -> bool {
        true
    }
    fn off(_: KeyEventState) -> bool {
        false
    }

    fn press(c: char) -> KeyEvent {
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::SHIFT,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn caps_lock_off_passes_everything_through() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, off);
        assert_eq!(keys.key(&press('A'), false, Instant::now()), Outcome::Pass);
    }

    #[test]
    fn a_is_middle_c_and_the_rows_are_a_piano() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        assert_eq!(
            keys.key(&press('A'), false, t),
            Outcome::Played(vec![Note::On { note: 60, velocity: 100 }])
        );
        assert_eq!(
            keys.key(&press('W'), false, t),
            Outcome::Played(vec![Note::On { note: 61, velocity: 100 }])
        );
        assert_eq!(
            keys.key(&press('"'), false, t),
            Outcome::Played(vec![Note::On { note: 77, velocity: 100 }])
        );
    }

    #[test]
    fn a_text_field_keeps_its_keys() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        assert_eq!(keys.key(&press('A'), true, Instant::now()), Outcome::Pass);
    }

    #[test]
    fn space_and_control_keys_pass_through() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        assert_eq!(keys.key(&press(' '), false, t), Outcome::Pass);
        let ctrl_s = KeyEvent { modifiers: KeyModifiers::CONTROL, ..press('s') };
        assert_eq!(keys.key(&ctrl_s, false, t), Outcome::Pass);
        let esc = KeyEvent { code: KeyCode::Esc, ..press('a') };
        assert_eq!(keys.key(&esc, false, t), Outcome::Pass);
    }

    #[test]
    fn other_letters_are_swallowed() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        assert_eq!(keys.key(&press('B'), false, Instant::now()), Outcome::Played(vec![]));
    }

    #[test]
    fn a_tap_lets_go_after_the_initial_delay() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        assert!(keys.tick(t + ms(300)).is_empty(), "let go before a repeat was due");
        assert_eq!(keys.tick(t + ms(600)), vec![Note::Off { note: 60 }]);
    }

    #[test]
    fn a_held_key_holds_while_it_repeats() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        let mut now = t + ms(375);
        assert_eq!(keys.key(&press('A'), false, now), Outcome::Played(vec![]));
        for _ in 0..30 {
            now += ms(30);
            assert_eq!(keys.key(&press('A'), false, now), Outcome::Played(vec![]));
            assert!(keys.tick(now + ms(10)).is_empty());
        }
        assert_eq!(keys.tick(now + ms(200)), vec![Note::Off { note: 60 }]);
    }

    #[test]
    fn a_quick_second_strike_plays_again() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        assert_eq!(
            keys.key(&press('A'), false, t + ms(120)),
            Outcome::Played(vec![Note::Off { note: 60 }, Note::On { note: 60, velocity: 100 }])
        );
    }

    /// Three strikes a second on one key: each one plays.
    #[test]
    fn a_strike_just_short_of_the_repeat_delay_plays_again() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        assert_eq!(
            keys.key(&press('A'), false, t + ms(320)),
            Outcome::Played(vec![Note::Off { note: 60 }, Note::On { note: 60, velocity: 100 }])
        );
    }

    /// Held, let go, struck again: the new strike is not a late repeat.
    #[test]
    fn a_strike_after_a_hold_plays_again() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        keys.key(&press('A'), false, t + ms(375));
        keys.key(&press('A'), false, t + ms(405));
        assert_eq!(
            keys.key(&press('A'), false, t + ms(530)),
            Outcome::Played(vec![Note::Off { note: 60 }, Note::On { note: 60, velocity: 100 }])
        );
    }

    fn with_kind(c: char, kind: KeyEventKind) -> KeyEvent {
        KeyEvent { kind, ..press(c) }
    }

    /// With key releases on, a note lasts exactly as long as its key: no
    /// timer ends it, and overlapping keys overlap.
    #[test]
    fn with_releases_a_note_ends_on_its_key_coming_up() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        keys.set_releases(true);
        let t = Instant::now();
        keys.key(&press('a'), false, t);
        assert_eq!(keys.key(&with_kind('a', KeyEventKind::Repeat), false, t + ms(400)), Outcome::Played(vec![]));
        assert_eq!(
            keys.key(&press('s'), false, t + ms(2000)),
            Outcome::Played(vec![Note::On { note: 62, velocity: 100 }])
        );
        assert!(keys.tick(t + ms(5000)).is_empty(), "a timer ended a held note");
        assert_eq!(
            keys.key(&with_kind('a', KeyEventKind::Release), false, t + ms(5000)),
            Outcome::Played(vec![Note::Off { note: 60 }])
        );
        assert_eq!(
            keys.key(&with_kind('s', KeyEventKind::Release), false, t + ms(5100)),
            Outcome::Played(vec![Note::Off { note: 62 }])
        );
    }

    /// A release with nothing held is the app's to ignore.
    #[test]
    fn a_stray_release_passes() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        keys.set_releases(true);
        assert_eq!(keys.key(&with_kind('b', KeyEventKind::Release), false, Instant::now()), Outcome::Pass);
    }

    #[test]
    fn a_letter_typed_under_caps_lock_is_a_capital() {
        let key = KeyEvent { state: KeyEventState::CAPS_LOCK, ..press('a') };
        assert_eq!(as_typed(key).code, KeyCode::Char('A'));
        assert_eq!(as_typed(press('a')).code, KeyCode::Char('a'));
    }

    #[test]
    fn octave_and_velocity_move_and_stop_at_the_ends() {
        let mut keys = VirtualKeys::with_caps_lock(REPEAT, on);
        let t = Instant::now();
        keys.key(&press('X'), false, t);
        keys.key(&press('V'), false, t);
        assert_eq!(
            keys.key(&press('A'), false, t),
            Outcome::Played(vec![Note::On { note: 72, velocity: 120 }])
        );
        for _ in 0..20 {
            keys.key(&press('X'), false, t);
            keys.key(&press('V'), false, t);
        }
        // The top key would be past 127; it is silent, not wrapped.
        keys.release_all();
        assert_eq!(keys.key(&press('"'), false, t), Outcome::Played(vec![]));
        assert_eq!(
            keys.key(&press('A'), false, t),
            Outcome::Played(vec![Note::On { note: 120, velocity: 127 }])
        );
        for _ in 0..20 {
            keys.key(&press('Z'), false, t);
            keys.key(&press('C'), false, t);
        }
        keys.release_all();
        assert_eq!(
            keys.key(&press('A'), false, t),
            Outcome::Played(vec![Note::On { note: 0, velocity: 1 }])
        );
    }

    #[test]
    fn names_read_like_a_daw() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(0), "C-1");
        let keys = VirtualKeys::with_caps_lock(REPEAT, on);
        assert_eq!(keys.range(), "C4–F5");
    }
}
