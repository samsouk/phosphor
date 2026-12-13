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
    /// Offer a keystroke to the virtual keyboard. True when it took it.
    pub(crate) fn virtual_keys_key(&mut self, key: &KeyEvent) -> bool {
        let typing = self.nav.input_modal.open
            || self.nav.file_picker.open
            || self.nav.preset_modal.open;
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
    /// the terminal for key releases exactly while Caps Lock is on.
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
    use crate::virtual_keys::{Repeat, VirtualKeys};

    fn app(caps_lock: fn(KeyEventState) -> bool) -> App {
        let mut app = App::new(EngineConfig { buffer_size: 64, sample_rate: 44100 }, false, false);
        let repeat = Repeat {
            initial: std::time::Duration::from_millis(375),
            interval: std::time::Duration::from_millis(30),
        };
        app.virtual_keys = VirtualKeys::with_caps_lock(repeat, caps_lock);
        app
    }

    fn press(app: &mut App, c: char) {
        app.handle_event(Event::Key(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }));
    }

    /// With Caps Lock on, `j` is a note, not "move down".
    #[test]
    fn caps_lock_turns_the_letters_into_notes() {
        let mut app = app(|_| true);
        press(&mut app, 'J');
        assert_eq!(app.nav.track_cursor, 0, "a key played as a note also ran its command");
        assert!(app.live_status().is_some_and(|s| s.contains("KEYS")));
    }

    /// Space still reaches the app, so the transport stays in reach.
    #[test]
    fn space_still_reaches_the_app() {
        let mut app = app(|_| true);
        press(&mut app, ' ');
        assert!(app.nav.space_menu.open);
    }

    #[test]
    fn caps_lock_off_leaves_the_keys_alone() {
        let mut app = app(|_| false);
        press(&mut app, 'j');
        assert_eq!(app.nav.track_cursor, 1);
    }
}
