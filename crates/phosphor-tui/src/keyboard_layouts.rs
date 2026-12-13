//! Which keys of the computer keyboard play which notes: layout profiles.
//!
//! A profile is three things: the keys that play, in order from the
//! octave's C upward, one semitone each; the two keys that move the octave
//! down and up; and the two that lower and raise the velocity.
//!
//! Four come built in:
//!
//! ```text
//! qwerty    a s d f g h j k l ; '   white      w e  t y u  o p   black
//!           z/x octave · c/v velocity
//! azerty    q s d f g h j k l m ù   white      z e  t y u  o p   black
//!           w/x octave · c/v velocity
//! qwertz    a s d f g h j k l ö ä   white      w e  t z u  o p   black
//!           y/x octave · c/v velocity
//! tracker   z s x d c v g b h n j m             one octave, bottom rows
//!           q 2 w 3 e r 5 t 6 y 7 u i 9 o 0 p   the next, top rows
//!           [/] octave · -/= velocity
//! ```
//!
//! # The file
//!
//! `keyboard.json` in the application directory (`~/.phosphor` on macOS and
//! Linux) picks one and may add more. It is its own file rather than a key in
//! `config.json`, because the theme writes that file whole and would drop it.
//!
//! ```json
//! {
//!   "layout": "mine",
//!   "layouts": {
//!     "mine": { "notes": "awsedftgyhujkolp;'", "octave": "zx", "velocity": "cv" }
//!   }
//! }
//! ```
//!
//! `notes` is a string read one character per semitone, from C. A layout of
//! the file's that has a built-in's name replaces it. One that is malformed
//! — empty, a key used twice — is left out, and the app says why. Space+K
//! (capital) moves to the next profile and writes its name back to
//! `layout`, keeping everything else in the file as it was.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The file, under the application directory.
const FILE: &str = "keyboard.json";

/// Where the profiles come from when there is no file or it names nothing.
pub(crate) const DEFAULT: &str = "qwerty";

/// The profiles every install has, as `(name, notes, octave, velocity)`.
const BUILT_IN: [(&str, &str, &str, &str); 4] = [
    ("qwerty", "awsedftgyhujkolp;'", "zx", "cv"),
    ("azerty", "qzsedftgyhujkolpmù", "wx", "cv"),
    ("qwertz", "awsedftgzhujkolpöä", "yx", "cv"),
    ("tracker", "zsxdcvgbhnjmq2w3er5t6y7ui9o0p", "[]", "-="),
];

/// One profile: which key plays which note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) name: String,
    /// The key for each semitone above the octave's C.
    notes: Vec<char>,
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
    /// A profile from its four parts, or why it can't be one.
    pub(crate) fn new(name: &str, notes: &str, octave: &str, velocity: &str) -> Result<Self, String> {
        let notes: Vec<char> = notes.chars().map(fold).collect();
        if notes.is_empty() {
            return Err(format!("layout {name}: no note keys"));
        }
        if notes.len() > 128 {
            return Err(format!("layout {name}: more than 128 note keys"));
        }
        let pair = |what: &str, keys: &str| -> Result<[char; 2], String> {
            match keys.chars().map(fold).collect::<Vec<_>>()[..] {
                [down, up] => Ok([down, up]),
                _ => Err(format!("layout {name}: {what} needs two keys, down then up")),
            }
        };
        let octave = pair("octave", octave)?;
        let velocity = pair("velocity", velocity)?;
        let mut all: Vec<char> = notes.iter().chain(&octave).chain(&velocity).copied().collect();
        all.sort_unstable();
        if let Some(w) = all.windows(2).find(|w| w[0] == w[1]) {
            return Err(format!("layout {name}: '{}' is used twice", w[0]));
        }
        if all.contains(&' ') {
            return Err(format!("layout {name}: space is the menu key and can't play"));
        }
        Ok(Self { name: name.to_string(), notes, octave, velocity })
    }

    /// The built-in profile of this name.
    pub(crate) fn built_in(name: &str) -> Option<Self> {
        let (name, notes, octave, velocity) = BUILT_IN.iter().find(|(n, ..)| *n == name)?;
        Self::new(name, notes, octave, velocity).ok()
    }

    /// What `c` does, if anything. The character as typed is tried first,
    /// so a layout may use `:` or `"`; then the key it was shifted from.
    pub(crate) fn role(&self, c: char) -> Option<Role> {
        self.role_exact(fold(c)).or_else(|| self.role_exact(unshift(c)))
    }

    fn role_exact(&self, c: char) -> Option<Role> {
        if let Some(i) = self.notes.iter().position(|k| *k == c) {
            return u8::try_from(i).ok().map(Role::Note);
        }
        let step = |pair: [char; 2]| match c {
            _ if c == pair[0] => Some(-1),
            _ if c == pair[1] => Some(1),
            _ => None,
        };
        step(self.octave).map(Role::Octave).or_else(|| step(self.velocity).map(Role::Velocity))
    }

    /// The highest semitone it reaches above the octave's C.
    pub(crate) fn top(&self) -> u8 {
        u8::try_from(self.notes.len() - 1).unwrap_or(127)
    }

    /// `z/x octave · c/v velocity`, for the status bar.
    pub(crate) fn help(&self) -> String {
        let [od, ou] = self.octave;
        let [vd, vu] = self.velocity;
        format!("{od}/{ou} octave · {vd}/{vu} velocity")
    }
}

/// Letters compare without case: Shift or Caps Lock may be on.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The US key a shifted symbol is typed on, for the built-in `;` and `'`.
fn unshift(c: char) -> char {
    match c {
        ':' => ';',
        '"' => '\'',
        '{' => '[',
        '}' => ']',
        '_' => '-',
        '+' => '=',
        _ => fold(c),
    }
}

/// A layout as the file spells it.
#[derive(Debug, Deserialize)]
struct Spelled {
    notes: String,
    #[serde(default = "default_octave")]
    octave: String,
    #[serde(default = "default_velocity")]
    velocity: String,
}

fn default_octave() -> String {
    "zx".into()
}
fn default_velocity() -> String {
    "cv".into()
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    layouts: BTreeMap<String, Spelled>,
}

/// Every profile there is, and which one is in use.
#[derive(Debug, Clone)]
pub(crate) struct Layouts {
    all: Vec<Layout>,
    at: usize,
    /// Where the choice is saved. `None` under test, and on a machine with
    /// no application directory.
    path: Option<PathBuf>,
}

impl Layouts {
    /// The built-ins alone, on qwerty, saved nowhere.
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
        let mut all: Vec<Layout> =
            BUILT_IN.iter().filter_map(|(n, ..)| Layout::built_in(n)).collect();
        for (name, spelled) in &file.layouts {
            match Layout::new(name, &spelled.notes, &spelled.octave, &spelled.velocity) {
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
        (Self { all, at, path }, problems)
    }

    pub(crate) fn current(&self) -> &Layout {
        &self.all[self.at]
    }

    /// Move to the next profile and save the choice. The words are what to
    /// tell the player if the save failed.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_is_well_formed() {
        for (name, ..) in BUILT_IN {
            assert!(Layout::built_in(name).is_some(), "{name} is malformed");
        }
    }

    #[test]
    fn qwerty_is_the_daw_layout() {
        let q = Layout::built_in("qwerty").unwrap();
        assert_eq!(q.role('a'), Some(Role::Note(0)));
        assert_eq!(q.role('W'), Some(Role::Note(1)));
        assert_eq!(q.role('"'), Some(Role::Note(17)));
        assert_eq!(q.role('z'), Some(Role::Octave(-1)));
        assert_eq!(q.role('v'), Some(Role::Velocity(1)));
        assert_eq!(q.role('b'), None);
    }

    #[test]
    fn azerty_puts_c_under_q() {
        let a = Layout::built_in("azerty").unwrap();
        assert_eq!(a.role('q'), Some(Role::Note(0)));
        assert_eq!(a.role('z'), Some(Role::Note(1)));
        assert_eq!(a.role('ù'), Some(Role::Note(17)));
        assert_eq!(a.role('w'), Some(Role::Octave(-1)));
    }

    #[test]
    fn tracker_spans_two_octaves_and_a_bit() {
        let t = Layout::built_in("tracker").unwrap();
        assert_eq!(t.role('z'), Some(Role::Note(0)));
        assert_eq!(t.role('m'), Some(Role::Note(11)));
        assert_eq!(t.role('q'), Some(Role::Note(12)));
        assert_eq!(t.role('p'), Some(Role::Note(28)));
        assert_eq!(t.role(']'), Some(Role::Octave(1)));
        assert_eq!(t.role('_'), Some(Role::Velocity(-1)));
    }

    #[test]
    fn no_file_is_qwerty() {
        let (l, problems) = Layouts::from_json(None, None);
        assert_eq!(l.current().name, "qwerty");
        assert!(problems.is_empty());
    }

    #[test]
    fn the_file_picks_and_adds() {
        let json = r#"{ "layout": "mine", "layouts": { "mine": { "notes": "asdf" } } }"#;
        let (l, problems) = Layouts::from_json(None, Some(json));
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(l.current().name, "mine");
        assert_eq!(l.current().role('f'), Some(Role::Note(3)));
        assert_eq!(l.current().role('z'), Some(Role::Octave(-1)), "octave keys default to z/x");
    }

    #[test]
    fn a_file_layout_replaces_a_built_in_of_its_name() {
        let json = r#"{ "layouts": { "qwerty": { "notes": "qwe", "octave": "12", "velocity": "34" } } }"#;
        let (l, _) = Layouts::from_json(None, Some(json));
        assert_eq!(l.current().role('q'), Some(Role::Note(0)));
        assert_eq!(l.current().role('a'), None);
        assert_eq!(l.all.len(), BUILT_IN.len());
    }

    #[test]
    fn a_bad_layout_is_left_out_and_said() {
        let json = r#"{ "layout": "bad", "layouts": { "bad": { "notes": "aaz" } } }"#;
        let (l, problems) = Layouts::from_json(None, Some(json));
        assert_eq!(l.current().name, "qwerty");
        assert!(problems.iter().any(|p| p.contains("used twice")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("no layout called bad")), "{problems:?}");
    }

    #[test]
    fn broken_json_still_plays() {
        let (l, problems) = Layouts::from_json(None, Some("{ nope"));
        assert_eq!(l.current().name, "qwerty");
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn next_cycles_and_saves_without_losing_the_rest() {
        let dir = std::env::temp_dir().join(format!("phosphor-layouts-{}", std::process::id()));
        let path = dir.join(FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let json = r#"{ "layouts": { "mine": { "notes": "asdf" } }, "other": 1 }"#;
        std::fs::write(&path, json).unwrap();
        let (mut l, _) = Layouts::from_json(Some(path.clone()), Some(json));
        assert_eq!(l.next(), None);
        assert_eq!(l.current().name, "azerty");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["layout"], "azerty");
        assert_eq!(saved["other"], 1);
        assert_eq!(saved["layouts"]["mine"]["notes"], "asdf");
        for _ in 0..BUILT_IN.len() {
            l.next();
        }
        assert_eq!(l.current().name, "qwerty", "wraps around past the file's own");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
