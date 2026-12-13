//! Export a session's clips as a Standard MIDI File (`.mid`).
//!
//! The way out of Phosphor and into anything else: another DAW, a notation
//! program, a hardware sequencer. It works from a [`SessionFile`] rather than
//! from live state so that the TUI's export and `phosphor --export-midi` on a
//! saved `.phos` are the same code and cannot disagree about what a song is.
//!
//! The file is format 1: a conductor track carrying the tempo and the 4/4
//! time signature, then one track per instrument track, named after it, in
//! the session's order. Ticks are written at Phosphor's own 960 PPQ, so no
//! note moves by so much as a tick on the way out.
//!
//! What is written is what plays: muted notes are left out, a note that runs
//! past the end of its clip is cut at the clip's end (playback stops it
//! there too), and recorded controllers — sustain, the wheels, aftertouch —
//! go out with the notes.
//!
//! A step sequencer has no clip to read, so its part is compiled by the
//! bounce's own generator — the one the audio thread runs — and laid end to
//! end from bar 1, which is where playback anchors a pattern, through to the
//! end of the song. See [`song_end`].
//!
//! Written by hand rather than through a MIDI crate: the format is a few
//! dozen lines to write, and every dependency is one more thing that has to
//! build on every machine `cargo install` meets.

use std::path::Path;

use anyhow::Result;
use phosphor_core::transport::Transport;

use crate::sequencer::compile::song_cycle;
use crate::session::{session_notes_to_snapshots, SessionFile};

/// The General MIDI drum channel, counting from zero. A Drum Rack goes out
/// on it so that a General MIDI player or a DAW's default drum map plays
/// drums rather than a piano.
const DRUM_CHANNEL: u8 = 9;

/// Encode a session as the bytes of a Standard MIDI File.
pub fn encode(session: &SessionFile) -> Vec<u8> {
    let mut tracks: Vec<Vec<u8>> = Vec::with_capacity(session.tracks.len() + 1);
    tracks.push(conductor_track(session.transport.tempo_bpm));
    let end = song_end(session);

    // Each melodic track gets its own channel, so that a player that merges
    // the tracks (anything General MIDI) still keeps the parts apart. Past
    // fifteen of them they have to share; the tracks still keep them apart
    // in a DAW.
    let mut next_channel = 0u8;
    for track in &session.tracks {
        let channel = if track.instrument_type == "drums" {
            DRUM_CHANNEL
        } else {
            let c = next_channel;
            next_channel = (next_channel + 1) % 16;
            if next_channel == DRUM_CHANNEL {
                next_channel += 1;
            }
            c
        };
        tracks.push(instrument_track(track, channel, end));
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // format 1
    out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
    out.extend_from_slice(&(Transport::PPQ as u16).to_be_bytes());
    for body in tracks {
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
    }
    out
}

/// Where the song ends, for a sequencer part to run to: the end of the last
/// clip on any track, or the loop's end if the loop is on and further.
///
/// A pattern repeats for as long as the transport runs, so something has to
/// say when to stop writing it. The clips are the song's own answer; the loop
/// is the answer for a song that is only patterns, which is played round its
/// loop. Zero when neither says anything, and a sequencer part is then one
/// time through.
pub fn song_end(session: &SessionFile) -> i64 {
    let clips = session
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .map(|c| c.start_tick + c.length_ticks)
        .max()
        .unwrap_or(0);
    let t = &session.transport;
    let loop_end = if t.loop_enabled {
        t.loop_end_ticks.unwrap_or(i64::from(t.loop_end_bar.saturating_sub(1)) * Transport::PPQ * 4)
    } else {
        0
    };
    clips.max(loop_end).max(0)
}

/// Write a session to `path` as a Standard MIDI File.
///
/// Through a temporary file and a rename, as sessions are: an export that
/// fails half way leaves whatever was there before, not half a file.
pub fn write(path: &Path, session: &SessionFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("mid.tmp");
    std::fs::write(&tmp, encode(session))?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Track 0: tempo and time signature, at tick zero.
fn conductor_track(tempo_bpm: f64) -> Vec<u8> {
    let mut body = Vec::new();
    // Microseconds per quarter note, in three bytes. Clamped so a tempo the
    // app would never hold still writes a valid file.
    let micros = (60_000_000.0 / tempo_bpm.max(1.0)).round().clamp(1.0, 16_777_215.0) as u32;
    delta(&mut body, 0);
    body.extend_from_slice(&[0xFF, 0x51, 0x03]);
    body.extend_from_slice(&micros.to_be_bytes()[1..]);
    // 4/4 — the only metre the transport counts in. 24 clocks per click,
    // eight 32nds to a quarter.
    delta(&mut body, 0);
    body.extend_from_slice(&[0xFF, 0x58, 0x04, 4, 2, 24, 8]);
    end_of_track(&mut body);
    body
}

/// One instrument track: its name, then every clip's notes and controllers
/// at their place in the song.
fn instrument_track(track: &crate::session::SessionTrack, channel: u8, song_end: i64) -> Vec<u8> {
    // (absolute tick, order at that tick, bytes). Offs sort ahead of ons on
    // the same tick, so a note repeated back to back is struck again rather
    // than cut off by its own predecessor's release.
    let mut events: Vec<(i64, u8, Vec<u8>)> = Vec::new();

    for clip in &track.clips {
        let length = clip.length_ticks.max(1);
        for note in session_notes_to_snapshots(&clip.notes, clip.length_ticks) {
            if note.muted || note.start_tick < 0 || note.start_tick >= length {
                continue;
            }
            let on = clip.start_tick + note.start_tick;
            let end = note.end_tick().min(length).max(note.start_tick + 1);
            let off = clip.start_tick + end;
            let key = note.note & 0x7F;
            events.push((on, 1, vec![0x90 | channel, key, note.velocity.clamp(1, 127)]));
            events.push((off, 0, vec![0x80 | channel, key, 0]));
        }
        for &(tick, status, data1, data2) in &clip.controls {
            if tick < 0 || tick >= length {
                continue;
            }
            let kind = status & 0xF0;
            let bytes = match kind {
                // Program change and channel pressure carry one data byte.
                0xC0 | 0xD0 => vec![kind | channel, data1 & 0x7F],
                0xA0 | 0xB0 | 0xE0 => vec![kind | channel, data1 & 0x7F, data2 & 0x7F],
                // Notes come from the note list; system messages have no
                // channel to put them on and are not recorded anyway.
                _ => continue,
            };
            // Controllers ahead of notes on the same tick: a sustain pedal
            // pressed with a chord has to be down before the chord sounds.
            events.push((clip.start_tick + tick, 0, bytes));
        }
    }
    if let Some(cycle) = track.sequencer.as_ref().and_then(|s| song_cycle(&s.to_state())) {
        let (pattern, length) = cycle;
        // Whole times through, at least one: a pattern cut off half way
        // would leave its last notes without their ends.
        let times = ((song_end + length - 1) / length).max(1);
        for time in 0..times {
            let origin = time * length;
            for e in &pattern {
                let key = e.data1 & 0x7F;
                if e.status & 0xF0 == 0x90 && e.data2 > 0 {
                    events.push((origin + e.tick, 1, vec![0x90 | channel, key, e.data2 & 0x7F]));
                } else if matches!(e.status & 0xF0, 0x80 | 0x90) {
                    events.push((origin + e.tick, 0, vec![0x80 | channel, key, 0]));
                }
            }
        }
    }
    events.sort_by_key(|(tick, order, _)| (*tick, *order));

    let mut body = Vec::new();
    delta(&mut body, 0);
    body.extend_from_slice(&[0xFF, 0x03]);
    let name = track.name.as_bytes();
    delta(&mut body, name.len() as u32);
    body.extend_from_slice(name);

    let mut now = 0i64;
    for (tick, _, bytes) in events {
        // A clip dragged before bar 1 has nothing before tick 0 to land on.
        let tick = tick.max(0);
        delta(&mut body, (tick - now) as u32);
        body.extend_from_slice(&bytes);
        now = tick;
    }
    end_of_track(&mut body);
    body
}

fn end_of_track(body: &mut Vec<u8>) {
    delta(body, 0);
    body.extend_from_slice(&[0xFF, 0x2F, 0x00]);
}

/// A MIDI variable-length quantity: seven bits a byte, high bit set on every
/// byte but the last.
fn delta(body: &mut Vec<u8>, mut value: u32) {
    let mut bytes = [0u8; 5];
    let mut n = 0;
    loop {
        bytes[n] = (value & 0x7F) as u8;
        n += 1;
        value >>= 7;
        if value == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        let more = if i > 0 { 0x80 } else { 0 };
        body.push(bytes[i] | more);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session as a player would leave it: a synth and a drum rack, two
    /// clips, a muted note, a note that runs past its clip, and a pedal.
    fn session() -> SessionFile {
        serde_json::from_str(r#"{
            "version": 2,
            "transport": {"tempo_bpm": 90.0, "loop_enabled": false,
                          "loop_start_bar": 1, "loop_end_bar": 5, "metronome": false},
            "tracks": [
                {"name": "Keys", "instrument_type": "synth", "synth_params": [],
                 "muted": false, "soloed": false, "armed": false, "volume": 1.0,
                 "color_index": 0,
                 "clips": [
                    {"start_tick": 3840, "length_ticks": 3840,
                     "notes": [
                        {"note": 60, "velocity": 100, "start_tick": 0, "duration_ticks": 960},
                        {"note": 64, "velocity": 90, "start_tick": 960, "duration_ticks": 960, "muted": true},
                        {"note": 67, "velocity": 80, "start_tick": 2880, "duration_ticks": 5000}
                     ],
                     "controls": [[0, 176, 64, 127], [1920, 176, 64, 0]]}
                 ]},
                {"name": "Drums", "instrument_type": "drums", "synth_params": [],
                 "muted": false, "soloed": false, "armed": false, "volume": 1.0,
                 "color_index": 1,
                 "clips": [
                    {"start_tick": 0, "length_ticks": 960,
                     "notes": [{"note": 36, "velocity": 127, "start_frac": 0.5, "duration_frac": 0.25}]}
                 ]}
            ]
        }"#).expect("test session parses")
    }

    /// One track as a reader sees it: (absolute tick, bytes) for every
    /// event, meta events included.
    type Track = Vec<(u32, Vec<u8>)>;

    /// What a reader of the file sees: track count, ticks per beat, tracks.
    fn decode(file: &[u8]) -> (u16, u16, Vec<Track>) {
        fn vlq(data: &[u8], at: &mut usize) -> u32 {
            let mut v = 0u32;
            loop {
                let b = data[*at];
                *at += 1;
                v = (v << 7) | (b & 0x7F) as u32;
                if b & 0x80 == 0 {
                    return v;
                }
            }
        }
        assert_eq!(&file[0..4], b"MThd");
        let format = u16::from_be_bytes([file[8], file[9]]);
        let count = u16::from_be_bytes([file[10], file[11]]);
        let ppq = u16::from_be_bytes([file[12], file[13]]);
        assert_eq!(format, 1);
        let mut at = 14;
        let mut tracks = Vec::new();
        for _ in 0..count {
            assert_eq!(&file[at..at + 4], b"MTrk");
            let len = u32::from_be_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &file[at + 8..at + 8 + len];
            at += 8 + len;
            let mut i = 0;
            let mut now = 0;
            let mut events = Vec::new();
            while i < body.len() {
                now += vlq(body, &mut i);
                let start = i;
                let status = body[i];
                if status == 0xFF {
                    i += 2;
                    let n = vlq(body, &mut i) as usize;
                    i += n;
                } else {
                    i += if matches!(status & 0xF0, 0xC0 | 0xD0) { 2 } else { 3 };
                }
                events.push((now, body[start..i].to_vec()));
            }
            assert_eq!(events.last().unwrap().1, vec![0xFF, 0x2F, 0x00], "no end of track");
            tracks.push(events);
        }
        assert_eq!(at, file.len(), "bytes after the last track");
        (count, ppq, tracks)
    }

    #[test]
    fn the_file_is_a_conductor_track_then_one_track_per_instrument() {
        let (count, ppq, tracks) = decode(&encode(&session()));
        assert_eq!(count, 3);
        assert_eq!(ppq as i64, Transport::PPQ, "ticks were rescaled on the way out");
        // 90 BPM is 666,667 µs a beat.
        assert_eq!(tracks[0][0], (0, vec![0xFF, 0x51, 0x03, 0x0A, 0x2C, 0x2B]));
        assert_eq!(tracks[1][0].1[..2], [0xFF, 0x03]);
        assert!(tracks[1][0].1.ends_with(b"Keys"));
        assert!(tracks[2][0].1.ends_with(b"Drums"));
    }

    #[test]
    fn notes_land_where_they_play_and_muted_ones_are_left_out() {
        let (_, _, tracks) = decode(&encode(&session()));
        let keys: Vec<_> = tracks[1][1..tracks[1].len() - 1].to_vec();
        assert_eq!(keys, vec![
            // The pedal goes down before the chord it holds.
            (3840, vec![0xB0, 64, 127]),
            (3840, vec![0x90, 60, 100]),
            (4800, vec![0x80, 60, 0]),
            (5760, vec![0xB0, 64, 0]),
            (6720, vec![0x90, 67, 80]),
            // Cut at the clip's end, as playback cuts it.
            (7680, vec![0x80, 67, 0]),
        ]);
    }

    #[test]
    fn drums_go_out_on_the_general_midi_drum_channel() {
        let (_, _, tracks) = decode(&encode(&session()));
        // An old fractional note converts exactly, as it does on load.
        assert_eq!(tracks[2][1], (480, vec![0x99, 36, 127]));
        assert_eq!(tracks[2][2], (720, vec![0x89, 36, 0]));
    }

    #[test]
    fn a_repeated_note_is_released_before_it_is_struck_again() {
        let mut s = session();
        s.tracks[0].clips[0].notes.push(serde_json::from_str(
            r#"{"note": 60, "velocity": 70, "start_tick": 960, "duration_ticks": 10}"#,
        ).unwrap());
        let (_, _, tracks) = decode(&encode(&s));
        let at_4800: Vec<_> = tracks[1].iter().filter(|(t, _)| *t == 4800).map(|(_, b)| b[0]).collect();
        assert_eq!(at_4800, vec![0x80, 0x90]);
    }

    /// A drum sequencer with four on the floor in its live slot, as a
    /// session stores it.
    fn four_on_the_floor() -> crate::sequencer::SessionSequencer {
        use crate::sequencer::ops::{dispatch, SeqOp};
        use crate::sequencer::SequencerState;
        use crate::state::{InstrumentType, TrackState};
        use phosphor_core::project::TrackKind;
        let mut track = TrackState::new("seq", 0, false, TrackKind::Instrument, vec![]);
        track.instrument_type = Some(InstrumentType::DrumRack);
        track.sequencer = Some(Box::new(SequencerState::new(InstrumentType::DrumRack)));
        for step in [0u8, 4, 8, 12] {
            dispatch(&mut track, SeqOp::SelectStep(step));
            dispatch(&mut track, SeqOp::ToggleStep);
        }
        crate::sequencer::SessionSequencer::from_state(
            track.sequencer.as_ref().unwrap(),
            InstrumentType::DrumRack,
            &[],
        )
    }

    fn note_ons(track: &[(u32, Vec<u8>)]) -> Vec<(u32, u8, u8)> {
        track
            .iter()
            .filter(|(_, b)| b[0] & 0xF0 == 0x90)
            .map(|(t, b)| (*t, b[0] & 0x0F, b[1]))
            .collect()
    }

    /// A sequencer track has no clips, and its part still goes out: the
    /// pattern from bar 1, repeated to the end of the song's last clip.
    #[test]
    fn a_sequencer_part_runs_from_bar_one_to_the_end_of_the_song() {
        let mut s = session();
        s.tracks[1].clips.clear();
        s.tracks[1].sequencer = Some(four_on_the_floor());
        // The keys clip ends at the end of bar 2.
        assert_eq!(song_end(&s), 7680);

        let (_, _, tracks) = decode(&encode(&s));
        let ons = note_ons(&tracks[2]);
        let ticks: Vec<u32> = ons.iter().map(|(t, _, _)| *t).collect();
        assert_eq!(ticks, vec![0, 960, 1920, 2880, 3840, 4800, 5760, 6720]);
        assert!(ons.iter().all(|&(_, ch, note)| ch == 9 && note == 36), "{ons:?}");
        let offs = tracks[2].iter().filter(|(_, b)| b[0] & 0xF0 == 0x80).count();
        assert_eq!(offs, 8, "a sequencer note was left sounding");
    }

    /// A song of nothing but a pattern plays round its loop, and with no
    /// loop either it is written one time through rather than not at all.
    #[test]
    fn a_song_that_is_only_a_pattern_runs_to_its_loop() {
        let mut s = session();
        s.tracks.truncate(2);
        s.tracks.remove(0);
        s.tracks[0].clips.clear();
        s.tracks[0].sequencer = Some(four_on_the_floor());

        s.transport.loop_enabled = true; // bars 1 to 5: four bars
        assert_eq!(note_ons(&decode(&encode(&s)).2[1]).len(), 16);

        s.transport.loop_enabled = false;
        assert_eq!(note_ons(&decode(&encode(&s)).2[1]).len(), 4);
    }

    #[test]
    fn delta_times_use_the_shortest_encoding() {
        for (value, bytes) in [
            (0u32, vec![0x00]),
            (0x7F, vec![0x7F]),
            (0x80, vec![0x81, 0x00]),
            (0x3FFF, vec![0xFF, 0x7F]),
            (0x0FFF_FFFF, vec![0xFF, 0xFF, 0xFF, 0x7F]),
        ] {
            let mut out = Vec::new();
            delta(&mut out, value);
            assert_eq!(out, bytes, "{value:#x}");
        }
    }

    #[test]
    fn writing_leaves_one_file_and_no_temporary() {
        let dir = std::env::temp_dir().join(format!("phosphor-midi-{}", std::process::id()));
        let path = dir.join("song.mid");
        write(&path, &session()).expect("writes");
        assert_eq!(std::fs::read(&path).unwrap(), encode(&session()));
        assert!(!dir.join("song.mid.tmp").exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
