pub const MAX_CHORD_NOTES: usize = 4;
const MAX_ACTIVE_HELD: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordType {
    Unison,
    Major,
    Minor,
    Sus2,
    Sus4,
    Power,
    Major7,
    Minor7,
    Octaves,
}

impl ChordType {
    pub const fn intervals(self) -> &'static [i8] {
        match self {
            ChordType::Unison => &[0],
            ChordType::Major => &[0, 4, 7],
            ChordType::Minor => &[0, 3, 7],
            ChordType::Sus2 => &[0, 2, 7],
            ChordType::Sus4 => &[0, 5, 7],
            ChordType::Power => &[0, 7, 12],
            ChordType::Major7 => &[0, 4, 7, 11],
            ChordType::Minor7 => &[0, 3, 7, 10],
            ChordType::Octaves => &[0, 12],
        }
    }
}

/// Fixed-capacity list of emitted MIDI notes (avoids heap allocation on audio thread).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteList {
    notes: [u8; MAX_CHORD_NOTES],
    len: usize,
}

impl NoteList {
    pub fn as_slice(&self) -> &[u8] {
        &self.notes[..self.len]
    }

    fn push(&mut self, note: u8) {
        if self.len < MAX_CHORD_NOTES {
            self.notes[self.len] = note;
            self.len += 1;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ActiveSlot {
    occupied: bool,
    channel: u8,
    input_note: u8,
    emitted: NoteList,
}

/// Pure-Rust MIDI chord generator that tracks exact emitted notes per held input key
/// so changing parameters mid-hold never leaves stuck MIDI notes.
pub struct ChordEngine {
    slots: [ActiveSlot; MAX_ACTIVE_HELD],
}

impl Default for ChordEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ChordEngine {
    pub fn new() -> Self {
        Self {
            slots: [ActiveSlot::default(); MAX_ACTIVE_HELD],
        }
    }

    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            *slot = ActiveSlot::default();
        }
    }

    /// Expands an incoming NoteOn into a chord, returning:
    /// `(notes_to_release_first, new_chord_notes, scaled_velocity)`.
    pub fn note_on(
        &mut self,
        channel: u8,
        input_note: u8,
        velocity: f32,
        chord: ChordType,
        transpose: i8,
        velocity_scale: f32,
    ) -> (NoteList, NoteList, f32) {
        let released = self.note_off(channel, input_note);

        let mut emitted = NoteList::default();
        for &interval in chord.intervals() {
            let candidate = input_note as i16 + transpose as i16 + interval as i16;
            if (0..=127).contains(&candidate) {
                emitted.push(candidate as u8);
            }
        }

        if let Some(slot) = self.slots.iter_mut().find(|s| !s.occupied) {
            slot.occupied = true;
            slot.channel = channel;
            slot.input_note = input_note;
            slot.emitted = emitted;
        }

        let scaled_vel = (velocity * velocity_scale).clamp(0.0, 1.0);
        (released, emitted, scaled_vel)
    }

    /// Returns the exact notes originally emitted for `(channel, input_note)` so they
    /// can be cleanly released.
    pub fn note_off(&mut self, channel: u8, input_note: u8) -> NoteList {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|s| s.occupied && s.channel == channel && s.input_note == input_note)
        {
            let emitted = slot.emitted;
            *slot = ActiveSlot::default();
            emitted
        } else {
            NoteList::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_c_major_triad() {
        let mut engine = ChordEngine::new();
        let (released, notes, vel) = engine.note_on(0, 60, 0.8, ChordType::Major, 0, 1.0);
        assert!(released.as_slice().is_empty());
        assert_eq!(notes.as_slice(), &[60, 64, 67]);
        assert!((vel - 0.8).abs() < 1e-6);
    }

    #[test]
    fn releases_exact_emitted_notes_even_after_param_change() {
        let mut engine = ChordEngine::new();
        // Press C4 while in Major +0
        let (_, on_notes, _) = engine.note_on(0, 60, 0.9, ChordType::Major, 0, 1.0);
        assert_eq!(on_notes.as_slice(), &[60, 64, 67]);

        // Even if the user changes ChordType/transpose in the UI before releasing C4,
        // note_off must still release [60, 64, 67] so no notes stick.
        let off_notes = engine.note_off(0, 60);
        assert_eq!(off_notes.as_slice(), &[60, 64, 67]);

        // Subsequent note_off is a no-op
        assert!(engine.note_off(0, 60).as_slice().is_empty());
    }

    #[test]
    fn skips_out_of_range_midi_notes() {
        let mut engine = ChordEngine::new();
        // Note 124 + Major7 (+0, +4, +7, +11) -> 124 is valid, 128/131/135 are out of 0..=127
        let (_, notes, _) = engine.note_on(0, 124, 1.0, ChordType::Major7, 0, 1.0);
        assert_eq!(notes.as_slice(), &[124]);
    }

    #[test]
    fn transpose_and_velocity_scaling_clamp_properly() {
        let mut engine = ChordEngine::new();
        let (_, notes, vel) = engine.note_on(0, 60, 0.9, ChordType::Minor, 12, 1.5);
        assert_eq!(notes.as_slice(), &[72, 75, 79]);
        assert_eq!(vel, 1.0);
    }
}
