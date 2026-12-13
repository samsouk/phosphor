//! Which keys of the computer keyboard play which notes: layout profiles.
//!
//! # Two layouts, kept apart
//!
//! A *musical* layout — piano, tracker, an isomorphic grid — is about where
//! keys sit under the fingers. A *typing* layout — QWERTY, AZERTY, QWERTZ,
//! Dvorak — is about which character each of those keys types. They have
//! nothing to do with each other, so they are not chosen together: the
//! musical layout is a profile, and the typing layout is whatever the
//! machine is set to.
//!
//! So a musical layout names physical keys, never characters. A key is
//! spelled by what it types on a US QWERTY keyboard — `a` is the key left of
//! the home row, wherever the system puts the letter A — and the typing
//! layout turns the character a keystroke arrives as back into that key.
//! Piano on an AZERTY Mac plays C on the key printed Q, and the status bar
//! says `w/x octave`, because that is what is printed on those keys.
//!
//! A terminal reports characters, not keys, and crossterm drops the kitty
//! protocol's physical-key field. So the system's active keyboard layout is
//! asked instead, key by key, whenever the keyboard is switched on: through
//! `UCKeyTranslate` on macOS, and `ToUnicodeEx` on the terminal window's
//! layout on Windows. Any layout works, and switching input source is
//! followed. Linux can't be asked from a terminal (under Wayland nothing
//! outside the compositor can), so there the typing layout is named in the
//! file (`typing`), and is QWERTY unless it says otherwise.
//!
//! # Built-in musical layouts
//!
//! Drawn on the keys' QWERTY names:
//!
//! ```text
//! piano     a s d f g h j k l ; '   white      w e  t y u  o p   black
//!           z/x octave · c/v velocity
//! tracker   z s x d c v g b h n j m             one octave, bottom rows
//!           q 2 w 3 e r 5 t 6 y 7 u i 9 o 0 p   the next, top rows
//!           ,/. octave · ;/' velocity
//! fourths   four rows of nine, a semitone a key, each row a fourth above
//!           the one below (z = C, a = F, q = B♭, 1 = E♭), like a bass neck
//!           / and ; octave · p and 0 velocity (the column on the right)
//! wicki     Wicki–Hayden: a whole tone a key, a fourth up-left, a fifth
//!           up-right, on the same 4 × 9 keys and the same right column
//! ```
//!
//! # The file
//!
//! `keyboard.json` in the application directory (`~/.phosphor` on macOS and
//! Linux) picks a musical layout and may add more:
//!
//! ```json
//! {
//!   "layout": "mine",
//!   "typing": "azerty",
//!   "layouts": {
//!     "mine": { "notes": "awsedftgyhujkolp;'", "octave": "zx", "velocity": "cv" },
//!     "grid": { "rows": [ { "keys": "zxcvbnm", "from": 0, "step": 2 },
//!                         { "keys": "asdfghj", "from": 5, "step": 2 } ] }
//!   }
//! }
//! ```
//!
//! Every key in it is spelled on QWERTY, as above. `notes` is a string read
//! one key per semitone from C; `rows` gives runs of keys that start on a
//! semitone and climb by `step`. Either or both. A layout with a built-in's
//! name replaces it; one that is malformed is left out, and the app says
//! why. `typing` (`qwerty`, `azerty`, `qwertz`, `dvorak`) overrides what the
//! system says. Space+K (capital) moves to the next musical layout and
//! writes its name back to `layout`, keeping the rest of the file as it was.
//!
//! A dead key (`^` on French AZERTY, `´` on German QWERTZ) sends nothing
//! until the next key, so it can't play. The built-ins keep off every key
//! that is dead on the common European layouts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The file, under the application directory.
const FILE: &str = "keyboard.json";

/// The musical layout when the file names none.
pub(crate) const DEFAULT: &str = "piano";

/// Every key a layout may use, by its US QWERTY name, in rows.
const POSITIONS: &str = "`1234567890-=qwertyuiop[]\\asdfghjkl;'zxcvbnm,./";

/// What each of [`POSITIONS`] types with Shift on US QWERTY.
const QWERTY_SHIFTED: &str = "~!@#$%^&*()_+QWERTYUIOP{}|ASDFGHJKL:\"ZXCVBNM<>?";

/// Typing layouts for when the system can't be asked: what each of
/// [`POSITIONS`] types, unshifted. PC variants.
const TYPING: [(&str, &str); 4] = [
    ("qwerty", POSITIONS),
    ("azerty", "²&é\"'(-è_çà)=azertyuiop^$*qsdfghjklmùwxcvbn,;:!"),
    ("qwertz", "^1234567890ß´qwertzuiopü+#asdfghjklöäyxcvbnm,.-"),
    ("dvorak", "`1234567890[]',.pyfgcrl/=\\aoeuidhtns-;qjkxbmwvz"),
];

/// A run of keys that climbs from one semitone by a fixed step.
struct Run {
    keys: &'static str,
    from: u8,
    step: u8,
}

const fn run(keys: &'static str, from: u8, step: u8) -> Run {
    Run { keys, from, step }
}

/// The built-in musical layouts: name, runs, octave keys, velocity keys.
const BUILT_IN: [(&str, &[Run], &str, &str); 4] = [
    ("piano", &[run("awsedftgyhujkolp;'", 0, 1)], "zx", "cv"),
    ("tracker", &[run("zsxdcvgbhnjmq2w3er5t6y7ui9o0p", 0, 1)], ",.", ";'"),
    (
        "fourths",
        &[run("zxcvbnm,.", 0, 1), run("asdfghjkl", 5, 1), run("qwertyuio", 10, 1), run("123456789", 15, 1)],
        "/;",
        "p0",
    ),
    (
        "wicki",
        &[run("zxcvbnm,.", 0, 2), run("asdfghjkl", 5, 2), run("qwertyuio", 10, 2), run("123456789", 15, 2)],
        "/;",
        "p0",
    ),
];

/// One musical layout: which key plays which note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) name: String,
    /// Each playing key, by QWERTY name, and its semitone above the
    /// octave's C. Isomorphic layouts have several keys on one note.
    keys: Vec<(char, u8)>,
    octave: [char; 2],
    velocity: [char; 2],
}

/// What a key does under a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// Plays this many semitones above the octave's C.
    Note(u8),
    /// Moves the octave by this much.
    Octave(i8),
    /// Steps the velocity by this much.
    Velocity(i8),
}

impl Layout {
    /// A layout from runs of keys, or why it can't be one.
    fn new(
        name: &str,
        runs: impl IntoIterator<Item = (String, u8, u8)>,
        octave: &str,
        velocity: &str,
    ) -> Result<Self, String> {
        let key = |c: char| -> Result<char, String> {
            let k = unshift(c);
            if POSITIONS.contains(k) {
                Ok(k)
            } else {
                Err(format!("layout {name}: '{c}' is not a key (spell keys as on US QWERTY)"))
            }
        };
        let mut keys = Vec::new();
        for (spelled, from, step) in runs {
            for (i, c) in spelled.chars().enumerate() {
                let semi = usize::from(from) + i * usize::from(step);
                let semi = u8::try_from(semi)
                    .ok()
                    .filter(|s| *s <= 127)
                    .ok_or_else(|| format!("layout {name}: '{c}' is past note 127"))?;
                keys.push((key(c)?, semi));
            }
        }
        if keys.is_empty() {
            return Err(format!("layout {name}: no note keys"));
        }
        let pair = |what: &str, spelled: &str| -> Result<[char; 2], String> {
            match spelled.chars().map(key).collect::<Result<Vec<_>, _>>()?[..] {
                [down, up] => Ok([down, up]),
                _ => Err(format!("layout {name}: {what} needs two keys, down then up")),
            }
        };
        let octave = pair("octave", octave)?;
        let velocity = pair("velocity", velocity)?;
        let mut all: Vec<char> = keys.iter().map(|(k, _)| *k).chain(octave).chain(velocity).collect();
        all.sort_unstable();
        if let Some(w) = all.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("layout {name}: '{}' is used twice", w[0]));
        }
        Ok(Self { name: name.to_string(), keys, octave, velocity })
    }

    /// The built-in layout of this name.
    pub(crate) fn built_in(name: &str) -> Option<Self> {
        let (name, runs, octave, velocity) = BUILT_IN.iter().find(|(n, ..)| *n == name)?;
        let runs = runs.iter().map(|r| (r.keys.to_string(), r.from, r.step));
        Self::new(name, runs, octave, velocity).ok()
    }

    /// What the key at QWERTY position `key` does, if anything.
    pub(crate) fn role(&self, key: char) -> Option<Role> {
        if let Some((_, semi)) = self.keys.iter().find(|(k, _)| *k == key) {
            return Some(Role::Note(*semi));
        }
        let step = |pair: [char; 2]| match key {
            _ if key == pair[0] => Some(-1),
            _ if key == pair[1] => Some(1),
            _ => None,
        };
        step(self.octave).map(Role::Octave).or_else(|| step(self.velocity).map(Role::Velocity))
    }

    /// The lowest and highest semitone it reaches above the octave's C.
    pub(crate) fn span(&self) -> (u8, u8) {
        let semis = self.keys.iter().map(|(_, s)| *s);
        (semis.clone().min().unwrap_or(0), semis.max().unwrap_or(0))
    }
}

/// Letters compare without case: Shift or Caps Lock may be on.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The US QWERTY key a character is typed on, for spelling keys in the file.
fn unshift(c: char) -> char {
    QWERTY_SHIFTED.chars().position(|s| s == c).and_then(|i| POSITIONS.chars().nth(i)).unwrap_or(fold(c))
}

/// Which character each key types, and back.
#[derive(Debug, Clone)]
pub(crate) struct Typing {
    /// For the tests to tell which table was chosen.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) name: String,
    /// Character typed → key, shifted characters included where known.
    to_key: HashMap<char, char>,
    /// Key → the character it types unshifted, for the status bar.
    label: HashMap<char, char>,
}

impl Typing {
    /// From what each of [`POSITIONS`] types, unshifted and (if known)
    /// shifted. `None` for a key that types nothing — a dead key.
    fn from_chars(name: &str, plain: &[Option<char>], shifted: &[Option<char>]) -> Self {
        let mut to_key = HashMap::new();
        let mut label = HashMap::new();
        for (i, key) in POSITIONS.chars().enumerate() {
            if let Some(Some(c)) = plain.get(i) {
                to_key.insert(*c, key);
                label.insert(key, *c);
            }
        }
        // Shifted second, so a character both ways keeps its plain key.
        for (i, key) in POSITIONS.chars().enumerate() {
            if let Some(Some(c)) = shifted.get(i) {
                to_key.entry(*c).or_insert(key);
            }
        }
        Self { name: name.to_string(), to_key, label }
    }

    /// One of the built-in tables.
    pub(crate) fn table(name: &str) -> Option<Self> {
        let (name, plain) = TYPING.iter().find(|(n, _)| *n == name)?;
        let plain: Vec<_> = plain.chars().map(Some).collect();
        let shifted: Vec<_> = if *name == "qwerty" {
            QWERTY_SHIFTED.chars().map(Some).collect()
        } else {
            Vec::new()
        };
        Some(Self::from_chars(name, &plain, &shifted))
    }

    /// The layout the system is typing with now, where it can be asked.
    fn system() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        system_typing()
    }

    /// The key a typed character came from.
    pub(crate) fn key(&self, c: char) -> Option<char> {
        self.to_key.get(&c).or_else(|| self.to_key.get(&fold(c))).copied()
    }

    /// What is printed on a key, near enough: what it types.
    pub(crate) fn label(&self, key: char) -> char {
        self.label.get(&key).copied().unwrap_or(key)
    }
}

/// A layout as the file spells it.
#[derive(Debug, Deserialize)]
struct Spelled {
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    rows: Vec<SpelledRun>,
    #[serde(default = "default_octave")]
    octave: String,
    #[serde(default = "default_velocity")]
    velocity: String,
}

#[derive(Debug, Deserialize)]
struct SpelledRun {
    keys: String,
    #[serde(default)]
    from: u8,
    #[serde(default = "one")]
    step: u8,
}

fn default_octave() -> String {
    "zx".into()
}
fn default_velocity() -> String {
    "cv".into()
}
fn one() -> u8 {
    1
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    typing: Option<String>,
    #[serde(default)]
    layouts: BTreeMap<String, Spelled>,
}

/// Every musical layout there is, which one is in use, and the typing
/// layout that turns characters into keys.
#[derive(Debug, Clone)]
pub(crate) struct Layouts {
    all: Vec<Layout>,
    at: usize,
    typing: Typing,
    /// The file's `typing`, which wins over the system.
    typing_named: Option<String>,
    /// Where the choice is saved. `None` under test, and on a machine with
    /// no application directory.
    path: Option<PathBuf>,
}

impl Layouts {
    /// The built-ins alone, on piano and QWERTY, saved nowhere.
    pub(crate) fn built_in() -> Self {
        Self::from_json(None, None).0
    }

    /// The application directory's file, if there is one. Problems with it
    /// come back as words for the status bar.
    pub(crate) fn load() -> (Self, Vec<String>) {
        if cfg!(test) {
            return (Self::built_in(), Vec::new());
        }
        let Some(path) = phosphor_app::paths::app_dir().map(|d| d.join(FILE)) else {
            return (Self::built_in(), Vec::new());
        };
        let text = std::fs::read_to_string(&path).ok();
        Self::from_json(Some(path), text.as_deref())
    }

    /// Built-ins, then the file's own in name order; a file's layout with a
    /// built-in's name takes its place.
    pub(crate) fn from_json(path: Option<PathBuf>, text: Option<&str>) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let file: File = match text.map(serde_json::from_str) {
            None => File::default(),
            Some(Ok(file)) => file,
            Some(Err(e)) => {
                problems.push(format!("{FILE}: {e}"));
                File::default()
            }
        };
        let mut all: Vec<Layout> = BUILT_IN.iter().filter_map(|(n, ..)| Layout::built_in(n)).collect();
        for (name, spelled) in &file.layouts {
            let runs = spelled
                .notes
                .iter()
                .map(|n| (n.clone(), 0, 1))
                .chain(spelled.rows.iter().map(|r| (r.keys.clone(), r.from, r.step)));
            match Layout::new(name, runs, &spelled.octave, &spelled.velocity) {
                Ok(layout) => match all.iter_mut().find(|l| l.name == *name) {
                    Some(slot) => *slot = layout,
                    None => all.push(layout),
                },
                Err(why) => problems.push(why),
            }
        }
        let wanted = file.layout.as_deref().unwrap_or(DEFAULT);
        let at = match all.iter().position(|l| l.name == wanted) {
            Some(at) => at,
            None => {
                problems.push(format!("{FILE}: no layout called {wanted}, using {DEFAULT}"));
                all.iter().position(|l| l.name == DEFAULT).unwrap_or(0)
            }
        };
        let typing_named = file.typing.filter(|name| {
            let known = Typing::table(name).is_some();
            if !known {
                problems.push(format!("{FILE}: no typing layout called {name}"));
            }
            known
        });
        let mut layouts = Self { all, at, typing: Typing::table("qwerty").expect("built in"), typing_named, path };
        layouts.refresh_typing();
        (layouts, problems)
    }

    /// Look again at how the machine types: the file's choice if it made
    /// one, else the system's, else QWERTY. Called when the keyboard is
    /// switched on, so a change of input source since is followed.
    pub(crate) fn refresh_typing(&mut self) {
        self.typing = self
            .typing_named
            .as_deref()
            .and_then(Typing::table)
            .or_else(Typing::system)
            .or_else(|| Typing::table("qwerty"))
            .expect("qwerty is built in");
    }

    pub(crate) fn current(&self) -> &Layout {
        &self.all[self.at]
    }

    #[cfg(test)]
    pub(crate) fn typing(&self) -> &Typing {
        &self.typing
    }

    /// A typed character's key and what it does there.
    pub(crate) fn find(&self, c: char) -> Option<(char, Role)> {
        let key = self.typing.key(c)?;
        Some((key, self.current().role(key)?))
    }

    /// The key a typed character came from, whatever it does.
    pub(crate) fn key_of(&self, c: char) -> Option<char> {
        self.typing.key(c)
    }

    /// `w/x octave · c/v velocity`, as printed on this machine's keys.
    pub(crate) fn help(&self) -> String {
        let l = self.current();
        let t = &self.typing;
        format!(
            "{}/{} octave · {}/{} velocity",
            t.label(l.octave[0]),
            t.label(l.octave[1]),
            t.label(l.velocity[0]),
            t.label(l.velocity[1])
        )
    }

    /// Move to the next musical layout and save the choice. The words are
    /// what to tell the player if the save failed.
    pub(crate) fn next(&mut self) -> Option<String> {
        self.at = (self.at + 1) % self.all.len();
        let path = self.path.clone()?;
        save_choice(&path, &self.current().name).err().map(|e| format!("{FILE}: not saved: {e}"))
    }
}

/// Write `layout` into the file, leaving whatever else it holds alone.
fn save_choice(path: &Path, name: &str) -> std::io::Result<()> {
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    value["layout"] = serde_json::Value::String(name.to_string());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&value).map_err(std::io::Error::other)?;
    std::fs::write(path, text + "\n")
}

/// A typing layout from asking the system key by key: `codes` are the
/// system's codes for each of [`POSITIONS`], and `translate` says what one
/// types, unshifted or shifted — `None` for nothing or a dead key.
#[cfg_attr(not(any(target_os = "macos", windows, test)), allow(dead_code))]
fn typing_from(codes: &[u16], translate: impl Fn(u16, bool) -> Option<char>) -> Typing {
    let plain: Vec<_> = codes.iter().map(|c| translate(*c, false)).collect();
    let shifted: Vec<_> = codes.iter().map(|c| translate(*c, true)).collect();
    Typing::from_chars("system", &plain, &shifted)
}

/// The macOS virtual key code of each of [`POSITIONS`] (ANSI).
#[cfg(target_os = "macos")]
const MAC_KEYCODES: [u16; 47] = [
    50, 18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24, // ` 1 2 … 0 - =
    12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30, 42, // q … p [ ] \
    0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39, // a … l ; '
    6, 7, 8, 9, 11, 45, 46, 43, 47, 44, // z … m , . /
];

/// Ask the active keyboard layout what each key types, plain and shifted.
#[cfg(target_os = "macos")]
fn system_typing() -> Option<Typing> {
    use std::ffi::c_void;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn TISCopyCurrentKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
        fn LMGetKbdType() -> u8;
        #[allow(clippy::too_many_arguments)]
        fn UCKeyTranslate(
            layout: *const c_void,
            key_code: u16,
            key_action: u16,
            modifier_key_state: u32,
            keyboard_type: u32,
            options: u32,
            dead_key_state: *mut u32,
            max_length: usize,
            actual_length: *mut usize,
            out: *mut u16,
        ) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(cf: *const c_void);
    }
    /// `kUCKeyActionDown`.
    const KEY_DOWN: u16 = 0;
    /// `shiftKey >> 8`, as `UCKeyTranslate` wants modifiers.
    const SHIFT: u32 = 0x02;

    // SAFETY: the input source is released once read from; the layout
    // data belongs to it and is only read while it is held. Called on the
    // main thread, as the Text Input Sources API requires.
    unsafe {
        let source = TISCopyCurrentKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let layout = if data.is_null() { std::ptr::null() } else { CFDataGetBytePtr(data) };
        let result = (!layout.is_null()).then(|| {
            let kbd = u32::from(LMGetKbdType());
            let translate = |code: u16, shift: bool| -> Option<char> {
                let mut dead = 0u32;
                let mut len = 0usize;
                let mut out = [0u16; 4];
                let status = UCKeyTranslate(
                    layout.cast(),
                    code,
                    KEY_DOWN,
                    if shift { SHIFT } else { 0 },
                    kbd,
                    0,
                    &mut dead,
                    out.len(),
                    &mut len,
                    out.as_mut_ptr(),
                );
                // A dead key types nothing yet and leaves a state behind.
                if status != 0 || dead != 0 || len != 1 {
                    return None;
                }
                char::from_u32(u32::from(out[0])).filter(|c| !c.is_control())
            };
            typing_from(&MAC_KEYCODES, translate)
        });
        CFRelease(source.cast_const());
        result
    }
}

/// The PC scan code (set 1) of each of [`POSITIONS`]: the key's place on
/// the board, whatever layout is loaded.
#[cfg(windows)]
const PC_SCANCODES: [u16; 47] = [
    0x29, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, // ` 1 … = 
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x1B, 0x2B, // q … \
    0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, // a … '
    0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, // z … /
];

/// Ask the keyboard layout of the window in front — the terminal's, which
/// is the one the player types with — what each key types. A console
/// program's own thread keeps the layout it started with, so it is not
/// asked.
#[cfg(windows)]
fn system_typing() -> Option<Typing> {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(window: *mut c_void, process: *mut u32) -> u32;
        fn GetKeyboardLayout(thread: u32) -> *mut c_void;
        fn MapVirtualKeyExW(code: u32, map_type: u32, layout: *mut c_void) -> u32;
        fn ToUnicodeEx(
            virtual_key: u32,
            scan_code: u32,
            key_state: *const u8,
            out: *mut u16,
            out_len: i32,
            flags: u32,
            layout: *mut c_void,
        ) -> i32;
    }
    /// `MAPVK_VSC_TO_VK_EX`: scan code to virtual key, this layout's.
    const SCAN_TO_VK: u32 = 3;
    /// `VK_SHIFT`.
    const VK_SHIFT: usize = 0x10;
    /// Leave the keyboard state alone, so a dead key asked about here is not
    /// waiting to land on the player's next keystroke (Windows 10 1607+).
    const NO_STATE_CHANGE: u32 = 0x4;

    // SAFETY: plain calls with values and buffers that live across them.
    unsafe {
        let window = GetForegroundWindow();
        let thread = if window.is_null() {
            0
        } else {
            GetWindowThreadProcessId(window, std::ptr::null_mut())
        };
        let layout = GetKeyboardLayout(thread);
        if layout.is_null() {
            return None;
        }
        Some(typing_from(&PC_SCANCODES, |scan, shift| {
            let vk = MapVirtualKeyExW(u32::from(scan), SCAN_TO_VK, layout);
            if vk == 0 {
                return None;
            }
            let mut state = [0u8; 256];
            if shift {
                state[VK_SHIFT] = 0x80;
            }
            let mut out = [0u16; 4];
            let n = ToUnicodeEx(
                vk,
                u32::from(scan),
                state.as_ptr(),
                out.as_mut_ptr(),
                out.len() as i32,
                NO_STATE_CHANGE,
                layout,
            );
            // Negative for a dead key; more than one for a ligature.
            if n != 1 {
                return None;
            }
            char::from_u32(u32::from(out[0])).filter(|c| !c.is_control())
        }))
    }
}

/// Linux and the rest: a terminal program can't see the keyboard layout —
/// under Wayland nothing outside the compositor can — so `typing` in the
/// file says it.
#[cfg(not(any(target_os = "macos", windows)))]
fn system_typing() -> Option<Typing> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_is_well_formed() {
        assert_eq!(POSITIONS.chars().count(), QWERTY_SHIFTED.chars().count());
        for (name, plain) in TYPING {
            assert_eq!(plain.chars().count(), POSITIONS.chars().count(), "typing {name}");
        }
        for (name, ..) in BUILT_IN {
            assert!(Layout::built_in(name).is_some(), "{name} is malformed");
        }
    }

    fn on(layouts: &Layouts, c: char) -> Option<Role> {
        layouts.find(c).map(|(_, role)| role)
    }

    fn with_typing(typing: &str) -> Layouts {
        let json = format!(r#"{{ "typing": "{typing}" }}"#);
        Layouts::from_json(None, Some(&json)).0
    }

    #[test]
    fn piano_on_qwerty_is_the_daw_layout() {
        let l = Layouts::built_in();
        assert_eq!(l.current().name, "piano");
        assert_eq!(on(&l, 'a'), Some(Role::Note(0)));
        assert_eq!(on(&l, 'W'), Some(Role::Note(1)));
        assert_eq!(on(&l, '"'), Some(Role::Note(17)));
        assert_eq!(on(&l, 'z'), Some(Role::Octave(-1)));
        assert_eq!(on(&l, 'v'), Some(Role::Velocity(1)));
        assert_eq!(on(&l, 'b'), None);
        assert_eq!(l.help(), "z/x octave · c/v velocity");
    }

    /// The same piano, typed on AZERTY: the keys are where they were.
    #[test]
    fn piano_on_azerty_stays_under_the_same_fingers() {
        let l = with_typing("azerty");
        assert_eq!(on(&l, 'q'), Some(Role::Note(0)), "the key printed Q is C");
        assert_eq!(on(&l, 'z'), Some(Role::Note(1)), "the key printed Z is C#");
        assert_eq!(on(&l, 'm'), Some(Role::Note(16)));
        assert_eq!(on(&l, 'ù'), Some(Role::Note(17)));
        assert_eq!(on(&l, 'w'), Some(Role::Octave(-1)));
        assert_eq!(on(&l, 'a'), None, "A on AZERTY is where Q is");
        assert_eq!(l.help(), "w/x octave · c/v velocity");
    }

    #[test]
    fn piano_on_dvorak_and_qwertz() {
        let d = with_typing("dvorak");
        assert_eq!(on(&d, 'a'), Some(Role::Note(0)));
        assert_eq!(on(&d, 'o'), Some(Role::Note(2)), "dvorak O sits on QWERTY S");
        let g = with_typing("qwertz");
        assert_eq!(on(&g, 'z'), Some(Role::Note(8)), "qwertz Z sits on QWERTY Y");
        assert_eq!(on(&g, 'y'), Some(Role::Octave(-1)));
    }

    #[test]
    fn tracker_spans_two_octaves_and_a_bit() {
        let t = Layout::built_in("tracker").unwrap();
        assert_eq!(t.role('z'), Some(Role::Note(0)));
        assert_eq!(t.role('m'), Some(Role::Note(11)));
        assert_eq!(t.role('q'), Some(Role::Note(12)));
        assert_eq!(t.role('p'), Some(Role::Note(28)));
        assert_eq!(t.role('.'), Some(Role::Octave(1)));
        assert_eq!(t.role('\''), Some(Role::Velocity(1)));
    }

    #[test]
    fn fourths_and_wicki_are_isomorphic() {
        let f = Layout::built_in("fourths").unwrap();
        assert_eq!(f.role('z'), Some(Role::Note(0)));
        assert_eq!(f.role('a'), Some(Role::Note(5)));
        assert_eq!(f.role('x'), Some(Role::Note(1)));
        assert_eq!(f.role('1'), Some(Role::Note(15)));
        assert_eq!(f.span(), (0, 23));
        let w = Layout::built_in("wicki").unwrap();
        assert_eq!(w.role('x'), Some(Role::Note(2)), "a whole tone to the right");
        assert_eq!(w.role('a'), Some(Role::Note(5)), "a fourth up-left");
        assert_eq!(w.role('s'), Some(Role::Note(7)), "a fifth up-right");
        assert_eq!(w.role('/'), Some(Role::Octave(-1)));
        assert_eq!(w.role('0'), Some(Role::Velocity(1)));
    }

    /// On the layouts a European types on, no built-in leans on a dead key.
    #[test]
    fn the_built_ins_keep_off_dead_keys() {
        let dead = ['^', '´', '`', '¨'];
        for (typing, _) in TYPING {
            let t = Typing::table(typing).unwrap();
            for (name, ..) in BUILT_IN {
                let l = Layout::built_in(name).unwrap();
                let used = l.keys.iter().map(|(k, _)| *k).chain(l.octave).chain(l.velocity);
                for key in used {
                    assert!(!dead.contains(&t.label(key)), "{name} uses a dead key on {typing}");
                }
            }
        }
    }

    /// The system is asked key by key; a dead key comes back as nothing.
    #[test]
    fn a_layout_asked_key_by_key() {
        let codes: Vec<u16> = (0..47).collect();
        let azerty: Vec<char> = TYPING[1].1.chars().collect();
        let t = typing_from(&codes, |code, shift| {
            let c = azerty[usize::from(code)];
            (c != '^').then(|| if shift { c.to_uppercase().next().unwrap() } else { c })
        });
        assert_eq!(t.key('q'), Some('a'));
        assert_eq!(t.key('Q'), Some('a'));
        assert_eq!(t.key('ù'), Some('\''));
        assert_eq!(t.key('^'), None, "a dead key is no key");
        assert_eq!(t.label('z'), 'w');
    }

    /// Asks this machine's real keyboard layout: `cargo test -- --ignored`.
    #[test]
    #[ignore = "reads the system keyboard layout"]
    fn the_system_layout_can_be_read() {
        let Some(t) = system_typing() else { panic!("no system layout") };
        let row: String = POSITIONS.chars().map(|k| t.label(k)).collect();
        println!("system types: {row}");
        assert_eq!(t.key(t.label('a')), Some('a'));
    }

    #[test]
    fn no_file_is_piano() {
        let (l, problems) = Layouts::from_json(None, None);
        assert_eq!(l.current().name, "piano");
        assert!(problems.is_empty());
    }

    #[test]
    fn the_file_picks_and_adds() {
        let json = r#"{ "layout": "mine", "layouts": {
            "mine": { "rows": [ { "keys": "zxc", "from": 3, "step": 2 } ], "octave": "12", "velocity": "34" } } }"#;
        let (l, problems) = Layouts::from_json(None, Some(json));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(l.current().name, "mine");
        assert_eq!(l.current().role('c'), Some(Role::Note(7)));
        assert_eq!(l.current().role(','), None);
    }

    #[test]
    fn a_file_layout_spells_keys_on_qwerty_and_defaults_its_controls() {
        let json = r#"{ "layout": "mine", "layouts": { "mine": { "notes": "asdf:" } } }"#;
        let (l, problems) = Layouts::from_json(None, Some(json));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(l.current().role(';'), Some(Role::Note(4)), "':' spells the ';' key");
        assert_eq!(l.current().role('z'), Some(Role::Octave(-1)), "octave keys default to z/x");
    }

    #[test]
    fn a_file_layout_replaces_a_built_in_of_its_name() {
        let json = r#"{ "layouts": { "piano": { "notes": "qwe", "octave": "12", "velocity": "34" } } }"#;
        let (l, _) = Layouts::from_json(None, Some(json));
        assert_eq!(l.current().role('q'), Some(Role::Note(0)));
        assert_eq!(l.current().role('a'), None);
        assert_eq!(l.all.len(), BUILT_IN.len());
    }

    #[test]
    fn a_bad_layout_is_left_out_and_said() {
        let json = r#"{ "layout": "bad", "typing": "klingon", "layouts": {
            "bad": { "notes": "aaz" }, "worse": { "notes": "é" } } }"#;
        let (l, problems) = Layouts::from_json(None, Some(json));
        assert_eq!(l.current().name, "piano");
        assert_eq!(l.typing().name, "qwerty");
        for want in ["used twice", "not a key", "no layout called bad", "no typing layout called klingon"] {
            assert!(problems.iter().any(|p| p.contains(want)), "{want}: {problems:?}");
        }
    }

    #[test]
    fn broken_json_still_plays() {
        let (l, problems) = Layouts::from_json(None, Some("{ nope"));
        assert_eq!(l.current().name, "piano");
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn next_cycles_and_saves_without_losing_the_rest() {
        let dir = std::env::temp_dir().join(format!("phosphor-layouts-{}", std::process::id()));
        let path = dir.join(FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let json = r#"{ "layouts": { "mine": { "notes": "asdf" } }, "typing": "azerty" }"#;
        std::fs::write(&path, json).unwrap();
        let (mut l, _) = Layouts::from_json(Some(path.clone()), Some(json));
        assert_eq!(l.next(), None);
        assert_eq!(l.current().name, "tracker");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["layout"], "tracker");
        assert_eq!(saved["typing"], "azerty");
        assert_eq!(saved["layouts"]["mine"]["notes"], "asdf");
        for _ in 0..BUILT_IN.len() {
            l.next();
        }
        assert_eq!(l.current().name, "piano", "wraps around past the file's own");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
