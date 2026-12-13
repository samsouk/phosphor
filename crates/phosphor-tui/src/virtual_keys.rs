//! The computer keyboard as a MIDI keyboard, switched on and off with Space+K.
//!
//! # The layout
//!
//! Which key plays what is a musical layout — piano by default, the way most
//! DAWs lay it out, drawn here on a QWERTY keyboard:
//!
//! ```text
//!   w e   t y u   o p          black keys
//!  a s d f g h j k l ; '       white keys, C to F
//!  z x  octave down / up
//!  c v  velocity down / up
//! ```
//!
//! A layout names physical keys, not letters, so it sits under the same
//! fingers on AZERTY, QWERTZ or Dvorak. Tracker and two isomorphic grids
//! come built in, more can be written into `keyboard.json`, and
//! Space+Shift+K steps through them. See [`crate::keyboard_layouts`].
//!
//! Every other printable key is swallowed while the keyboard is on: a letter
//! next to the piano is a command to the rest of the app, and a stray one
//! would do something unexpected mid-phrase. Space, Esc, Enter, the arrows
//! and Ctrl combinations still pass through, so the transport — and Space+K,
//! to switch it off — stay in reach.
//!
//! # Holding a note
//!
//! A terminal that speaks the kitty keyboard protocol (Ghostty, kitty,
//! WezTerm, iTerm2) can report a key coming back up. The app asks for that
//! while the keyboard is on (see `App::tick_virtual_keys`), and then a note
//! lasts exactly as long as its key is down — legato and chords included.
//! The protocol is switched off again with the keyboard, so the rest of the
//! app never sees it.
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

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

use crate::keyboard_layouts::{Layouts, Role};

/// Octaves are numbered so that MIDI note 60 is C4.
/// The lowest octave: the first note key is C-1, MIDI note 0.
const MIN_OCTAVE: i8 = -1;
/// The highest: the first note key is C9, MIDI note 120. Keys above G9 play
/// nothing.
const MAX_OCTAVE: i8 = 9;
/// Where it starts: the first note key is C4, MIDI note 60 (middle C).
const START_OCTAVE: i8 = 4;
/// What the velocity keys step through.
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
    /// The physical key, by its QWERTY name, so its release finds it
    /// whatever Shift did to the character.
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
    /// Space+K turns it on and off.
    on: bool,
    /// Which key plays what.
    layouts: Layouts,
    octave: i8,
    velocity: u8,
    repeat: Repeat,
    held: Vec<Held>,
    /// Whether the terminal is reporting key releases. Then a note ends on
    /// its key's release and never on a timer.
    releases: bool,
    /// The status bar's line, kept current as the settings change.
    banner: String,
    /// What was wrong with `keyboard.json`, said the first time the
    /// keyboard is switched on.
    problems: Vec<String>,
}

impl VirtualKeys {
    pub(crate) fn new(repeat: Repeat, layouts: Layouts) -> Self {
        let mut keys = Self {
            on: false,
            layouts,
            octave: START_OCTAVE,
            velocity: START_VELOCITY,
            repeat,
            held: Vec::new(),
            releases: false,
            banner: String::new(),
            problems: Vec::new(),
        };
        keys.refresh_banner();
        keys
    }

    pub(crate) fn with_problems(self, problems: Vec<String>) -> Self {
        Self { problems, ..self }
    }

    /// What was wrong with the layout file, once: empty after the first ask.
    pub(crate) fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
    }

    /// Whether the keyboard is playing.
    pub(crate) fn is_on(&self) -> bool {
        self.on
    }

    /// Space+K. Switched off, every note still down is let go.
    /// Switched on, the typing layout is looked at again, so a change of
    /// input source since last time is followed.
    pub(crate) fn toggle(&mut self) -> Vec<Note> {
        self.on = !self.on;
        if !self.on {
            return self.release_all();
        }
        self.layouts.refresh_typing();
        self.refresh_banner();
        Vec::new()
    }

    /// Space+Shift+K: the next layout profile. Notes down are let go, since
    /// their keys may mean something else now. The words are for the status
    /// bar.
    pub(crate) fn next_layout(&mut self) -> (Vec<Note>, String) {
        let off = self.release_all();
        let problem = self.layouts.next();
        self.refresh_banner();
        let name = &self.layouts.current().name;
        let words = problem.map_or_else(|| format!("keys: layout {name}"), |p| format!("keys: layout {name} · {p}"));
        (off, words)
    }

    /// The layout profile in use.
    #[cfg(test)]
    pub(crate) fn layout_name(&self) -> &str {
        &self.layouts.current().name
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
    /// `typing` is true when a text field or the Space menu has the keys, and
    /// then the keyboard keeps out of the way.
    pub(crate) fn key(&mut self, key: &KeyEvent, typing: bool, now: Instant) -> Outcome {
        // A release always ends its note, even one struck before a text
        // field opened or the keyboard went off.
        if key.kind == KeyEventKind::Release {
            if let KeyCode::Char(c) = key.code {
                let key = self.layouts.key_of(c);
                if let Some(at) = self.held.iter().position(|h| Some(h.key) == key) {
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
        let Some((at, role)) = self.layouts.find(c) else { return Outcome::Played(Vec::new()) };
        let semi = match role {
            Role::Octave(by) => return self.shift_octave(by),
            Role::Velocity(by) => return self.shift_velocity(by),
            Role::Note(semi) => semi,
        };
        // A key held down repeats. With releases on, the terminal says so,
        // and the note simply carries on. Octave and velocity keys sweep.
        if self.releases && key.kind == KeyEventKind::Repeat {
            return Outcome::Played(Vec::new());
        }
        let Some(note) = self.note_for(semi) else { return Outcome::Played(Vec::new()) };
        Outcome::Played(self.strike(at, note, now))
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
    /// and of every note if the keyboard is off.
    pub(crate) fn tick(&mut self, now: Instant) -> Vec<Note> {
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

    /// The notes the lowest and highest key play, by name.
    fn range(&self) -> String {
        let (lo, hi) = self.layouts.current().span();
        let lo = self.note_for(lo).map_or("-".into(), note_name);
        let hi = self.note_for(hi).map_or("-".into(), note_name);
        format!("{lo}–{hi}")
    }

    /// The status bar's line while the keyboard is on.
    pub(crate) fn banner(&self) -> &str {
        &self.banner
    }

    fn refresh_banner(&mut self) {
        self.banner = format!(
            "♪ KEYS {} {} · vel {} · {}{} · spc+K layout · spc+k exit",
            self.layouts.current().name,
            self.range(),
            self.velocity,
            self.layouts.help(),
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

/// Windows keeps a delay of 0–3 (250 ms to a second) and a speed of 0–31
/// (about 2.5 to 30 repeats a second).
#[cfg(windows)]
fn system_repeat() -> Option<Repeat> {
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, out: *mut u32, ini: u32) -> i32;
    }
    const SPI_GETKEYBOARDDELAY: u32 = 0x16;
    const SPI_GETKEYBOARDSPEED: u32 = 0x0A;
    let read = |action| {
        let mut value = 0u32;
        // SAFETY: both settings are written as one 32-bit integer.
        (unsafe { SystemParametersInfoW(action, 0, &mut value, 0) } != 0).then_some(value)
    };
    Some(windows_repeat(read(SPI_GETKEYBOARDDELAY)?, read(SPI_GETKEYBOARDSPEED)?))
}

/// Windows' two settings, as times.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_repeat(delay: u32, speed: u32) -> Repeat {
    let per_second = 2.5 + f64::from(speed.min(31)) * (30.0 - 2.5) / 31.0;
    Repeat {
        initial: Duration::from_millis(250 * (u64::from(delay.min(3)) + 1)),
        interval: Duration::from_secs_f64(1.0 / per_second),
    }
}

/// Linux and the other Unixes: the desktop's setting where there is one to
/// ask, else the X server's. GNOME and KDE come first because under Wayland
/// the X server is only Xwayland, which doesn't know what the desktop set.
#[cfg(all(unix, not(target_os = "macos")))]
fn system_repeat() -> Option<Repeat> {
    let run = |program: &str, args: &[&str]| -> Option<String> {
        let out = std::process::Command::new(program).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_uppercase();
    if desktop.contains("GNOME") || desktop.contains("UNITY") || desktop.contains("CINNAMON") {
        let get = |key| run("gsettings", &["get", "org.gnome.desktop.peripherals.keyboard", key]);
        let delay = get("delay").as_deref().and_then(gsettings_number);
        let interval = get("repeat-interval").as_deref().and_then(gsettings_number);
        if let (Some(delay), Some(interval)) = (delay, interval) {
            return Some(Repeat {
                initial: Duration::from_millis(delay),
                interval: Duration::from_millis(interval),
            });
        }
    }
    if desktop.contains("KDE") {
        let get = |key| {
            ["kreadconfig6", "kreadconfig5"].iter().find_map(|program| {
                run(program, &["--file", "kcminputrc", "--group", "Keyboard", "--key", key])
            })
        };
        // KDE's own defaults, for a key it never wrote.
        let delay = get("RepeatDelay").and_then(|s| s.trim().parse().ok()).unwrap_or(600.0);
        let rate = get("RepeatRate").and_then(|s| s.trim().parse().ok()).unwrap_or(25.0);
        return Some(rate_repeat(delay, rate));
    }
    if std::env::var_os("DISPLAY").is_some() {
        if let Some((delay, rate)) = run("xset", &["q"]).as_deref().and_then(xset_repeat) {
            return Some(rate_repeat(delay, rate));
        }
    }
    None
}

/// A delay in milliseconds and a rate in repeats a second, as times.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn rate_repeat(delay: f64, rate: f64) -> Repeat {
    Repeat {
        initial: Duration::from_secs_f64(delay.max(0.0) / 1000.0),
        interval: Duration::from_secs_f64(1.0 / rate.clamp(1.0, 1000.0)),
    }
}

/// `uint32 500` → 500.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn gsettings_number(out: &str) -> Option<u64> {
    out.split_whitespace().last()?.parse().ok()
}

/// From `xset q`: `auto repeat delay:  660    repeat rate:  25`.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn xset_repeat(out: &str) -> Option<(f64, f64)> {
    let line = out.lines().find(|l| l.contains("auto repeat delay:"))?;
    let after = |label: &str| -> Option<f64> {
        line.split(label).nth(1)?.split_whitespace().next()?.parse().ok()
    };
    Some((after("auto repeat delay:")?, after("repeat rate:")?))
}

#[cfg(not(any(unix, windows)))]
fn system_repeat() -> Option<Repeat> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEventKind;

    const REPEAT: Repeat =
        Repeat { initial: Duration::from_millis(375), interval: Duration::from_millis(30) };

    fn on() -> VirtualKeys {
        let mut keys = off();
        keys.toggle();
        keys
    }
    fn off() -> VirtualKeys {
        VirtualKeys::new(REPEAT, Layouts::built_in())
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
    fn off_passes_everything_through() {
        let mut keys = off();
        assert_eq!(keys.key(&press('A'), false, Instant::now()), Outcome::Pass);
    }

    #[test]
    fn a_is_middle_c_and_the_rows_are_a_piano() {
        let mut keys = on();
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
        let mut keys = on();
        assert_eq!(keys.key(&press('A'), true, Instant::now()), Outcome::Pass);
    }

    #[test]
    fn space_and_control_keys_pass_through() {
        let mut keys = on();
        let t = Instant::now();
        assert_eq!(keys.key(&press(' '), false, t), Outcome::Pass);
        let ctrl_s = KeyEvent { modifiers: KeyModifiers::CONTROL, ..press('s') };
        assert_eq!(keys.key(&ctrl_s, false, t), Outcome::Pass);
        let esc = KeyEvent { code: KeyCode::Esc, ..press('a') };
        assert_eq!(keys.key(&esc, false, t), Outcome::Pass);
    }

    #[test]
    fn other_letters_are_swallowed() {
        let mut keys = on();
        assert_eq!(keys.key(&press('B'), false, Instant::now()), Outcome::Played(vec![]));
    }

    #[test]
    fn a_tap_lets_go_after_the_initial_delay() {
        let mut keys = on();
        let t = Instant::now();
        keys.key(&press('A'), false, t);
        assert!(keys.tick(t + ms(300)).is_empty(), "let go before a repeat was due");
        assert_eq!(keys.tick(t + ms(600)), vec![Note::Off { note: 60 }]);
    }

    #[test]
    fn a_held_key_holds_while_it_repeats() {
        let mut keys = on();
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
        let mut keys = on();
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
        let mut keys = on();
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
        let mut keys = on();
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
        let mut keys = on();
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
        let mut keys = on();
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
        let mut keys = on();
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
    fn switching_off_lets_go_of_every_note() {
        let mut keys = on();
        let t = Instant::now();
        keys.key(&press('a'), false, t);
        keys.key(&press('s'), false, t);
        assert_eq!(keys.toggle(), vec![Note::Off { note: 60 }, Note::Off { note: 62 }]);
        assert!(!keys.is_on());
        assert_eq!(keys.key(&press('a'), false, t), Outcome::Pass);
    }

    #[test]
    fn the_next_layout_moves_the_keys() {
        let mut keys = on();
        let t = Instant::now();
        keys.key(&press('a'), false, t);
        let (off, words) = keys.next_layout();
        assert_eq!(off, vec![Note::Off { note: 60 }], "a held note outlived its layout");
        assert_eq!(words, "keys: layout tracker");
        assert!(keys.banner().contains("tracker"));
        assert_eq!(
            keys.key(&press('q'), false, t),
            Outcome::Played(vec![Note::On { note: 72, velocity: 100 }])
        );
        assert_eq!(keys.range(), "C4–E6");
    }

    /// Released with Shift down, a key still finds its note.
    #[test]
    fn a_release_finds_its_note_whatever_shift_did() {
        let mut keys = on();
        keys.set_releases(true);
        let t = Instant::now();
        keys.key(&press(';'), false, t);
        assert_eq!(
            keys.key(&with_kind(':', KeyEventKind::Release), false, t),
            Outcome::Played(vec![Note::Off { note: 76 }])
        );
    }

    #[test]
    fn repeat_settings_read_from_each_system() {
        let w = windows_repeat(1, 31);
        assert_eq!(w.initial, ms(500));
        assert_eq!(w.interval.as_millis(), 33);
        assert_eq!(windows_repeat(0, 0).interval.as_millis(), 400);
        assert_eq!(gsettings_number("uint32 500\n"), Some(500));
        let xset = "Keyboard Control:\n  auto repeat:  on    key click percent:  0    LED mask:  00000000\n  \
                    XKB indicators:\n  auto repeat delay:  660    repeat rate:  25\n";
        assert_eq!(xset_repeat(xset), Some((660.0, 25.0)));
        let x = rate_repeat(660.0, 25.0);
        assert_eq!((x.initial, x.interval), (ms(660), ms(40)));
    }

    #[test]
    fn names_read_like_a_daw() {
        assert_eq!(note_name(60), "C4");
        assert_eq!(note_name(0), "C-1");
        let keys = on();
        assert_eq!(keys.range(), "C4–F5");
    }
}
