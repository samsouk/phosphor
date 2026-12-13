//! App methods: the computer keyboard as a MIDI keyboard.
//!
//! The notes go where a hardware keyboard's go: into the engine's MIDI ring,
//! for the instrument, and through [`App::handle_tap_event`], for recording,
//! step record and the practice room. So anything a MIDI keyboard can do,
//! this can too.

use super::*;

use crossterm::event::KeyEvent;
use phosphor_midi::{MidiMessage, MidiMessageType};

use crate::virtual_keys::{Note, Outcome};

impl App {
    /// Space+K: the letters play, or go back to being commands.
    pub(crate) fn toggle_virtual_keys(&mut self) {
        let notes = self.virtual_keys.toggle();
        self.play_virtual(&notes);
        if !self.virtual_keys.is_on() {
            self.flash("keys off".to_string());
            return;
        }
        // The banner takes over the status bar once this has had its say.
        let problems = self.virtual_keys.take_problems();
        if !problems.is_empty() {
            self.flash(format!("keys: {}", problems.join(" · ")));
        } else {
            self.status_message = None;
        }
    }

    /// Space+Shift+K: the next layout profile, saved for next time.
    pub(crate) fn next_keyboard_layout(&mut self) {
        let (notes, words) = self.virtual_keys.next_layout();
        self.play_virtual(&notes);
        self.flash(words);
    }

    /// Offer a keystroke to the virtual keyboard. True when it took it.
    pub(crate) fn virtual_keys_key(&mut self, key: &KeyEvent) -> bool {
        // The Space menu's keys are its own: `k` there is the way back out.
        let typing = self.nav.input_modal.open
            || self.nav.file_picker.open
            || self.nav.preset_modal.open
            || self.nav.space_menu.open;
        match self.virtual_keys.key(key, typing, std::time::Instant::now()) {
            Outcome::Pass => false,
            Outcome::Played(notes) => {
                self.play_virtual(&notes);
                true
            }
            Outcome::Changed(words) => {
                self.flash(words);
                true
            }
        }
    }

    /// Once a frame: let go of the notes whose keys have come up, and ask
    /// the terminal for key releases exactly while the keyboard is on.
    pub(crate) fn tick_virtual_keys(&mut self) {
        let mut notes = self.virtual_keys.tick(std::time::Instant::now());
        let want = self.key_releases_supported && self.virtual_keys.is_on();
        if want != self.key_releases_on && self.switch_key_releases(want) {
            self.key_releases_on = want;
            notes.extend(self.virtual_keys.set_releases(want));
        }
        self.play_virtual(&notes);
    }

    /// Every key reported as an escape code, presses, repeats and releases
    /// alike: a text key's release is only sent when every key is, and the
    /// shifted character rides along so Shift still types what it should.
    fn switch_key_releases(&self, on: bool) -> bool {
        use crossterm::event::{
            KeyboardEnhancementFlags as F, PopKeyboardEnhancementFlags,
            PushKeyboardEnhancementFlags,
        };
        let mut out = std::io::stdout();
        let done = if on {
            execute!(
                out,
                PushKeyboardEnhancementFlags(
                    F::DISAMBIGUATE_ESCAPE_CODES
                        | F::REPORT_EVENT_TYPES
                        | F::REPORT_ALL_KEYS_AS_ESCAPE_CODES
                        | F::REPORT_ALTERNATE_KEYS
                )
            )
        } else {
            execute!(out, PopKeyboardEnhancementFlags)
        };
        crate::debug_log::system(&format!("keyboard: key releases on={on} ok={}", done.is_ok()));
        done.is_ok()
    }

    fn play_virtual(&mut self, notes: &[Note]) {
        for &note in notes {
            let (message_type, raw) = match note {
                Note::On { note, velocity } => (
                    MidiMessageType::NoteOn { channel: 0, note, velocity },
                    [0x90, note, velocity],
                ),
                Note::Off { note } => {
                    (MidiMessageType::NoteOff { channel: 0, note, velocity: 0 }, [0x80, note, 0])
                }
            };
            let stamp = Some(phosphor_midi::clock::now_micros());
            let message = MidiMessage { received_micros: stamp, message_type, raw, len: 3 };
            if let Ok(mut ring) = self.virtual_keys_tx.lock() {
                ring.push(message);
            }
            self.handle_tap_event(message_type, stamp);
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
    use phosphor_core::EngineConfig;

    use crate::app::App;

    fn app() -> App {
        App::new(EngineConfig { buffer_size: 64, sample_rate: 44100 }, false, false)
    }

    fn press(app: &mut App, c: char) {
        app.handle_event(Event::Key(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE },
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }));
    }

    fn keys_on(app: &mut App) {
        press(app, ' ');
        press(app, 'k');
        assert!(app.virtual_keys.is_on(), "space+k did not switch the keyboard on");
    }

    /// Space+K on: `j` is a note, not "move down".
    #[test]
    fn space_k_turns_the_letters_into_notes() {
        let mut app = app();
        keys_on(&mut app);
        assert!(!app.nav.space_menu.open);
        press(&mut app, 'j');
        assert_eq!(app.nav.track_cursor, 0, "a key played as a note also ran its command");
        assert!(app.live_status().is_some_and(|s| s.contains("KEYS")));
    }

    /// Space reaches the app, and Space+K again gives the letters back.
    #[test]
    fn space_k_again_switches_it_off() {
        let mut app = app();
        keys_on(&mut app);
        press(&mut app, ' ');
        assert!(app.nav.space_menu.open);
        press(&mut app, 'k');
        assert!(!app.virtual_keys.is_on());
        press(&mut app, 'j');
        assert_eq!(app.nav.track_cursor, 1);
    }

    #[test]
    fn off_by_default_the_keys_are_left_alone() {
        let mut app = app();
        press(&mut app, 'j');
        assert_eq!(app.nav.track_cursor, 1);
    }

    #[test]
    fn space_shift_k_moves_to_the_next_layout() {
        let mut app = app();
        keys_on(&mut app);
        press(&mut app, ' ');
        press(&mut app, 'K');
        assert_eq!(app.virtual_keys.layout_name(), "tracker");
        assert!(app.virtual_keys.is_on());
    }
}
