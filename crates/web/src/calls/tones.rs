//! The sounds around a call, made on the spot.

use std::time::Duration;

use leptos::prelude::*;
use wasm_bindgen::JsValue;
use web_sys::{AudioContext, OscillatorType};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tune {
    /// Somebody calls me.
    Incoming,
    /// It rings at the other end.
    Outgoing,
    /// The call is over.
    Over,
}

/// Pitch in Hz, when it begins and how long it lasts, both in seconds.
type Note = (f32, f64, f64);

impl Tune {
    /// The notes, how loud they are, and after how many milliseconds they start again.
    fn score(self) -> (&'static [Note], f32, Option<u64>) {
        match self {
            Self::Incoming => (
                &[
                    (659.3, 0.0, 0.16),
                    (830.6, 0.18, 0.16),
                    (987.8, 0.36, 0.34),
                    (830.6, 0.9, 0.16),
                    (987.8, 1.08, 0.4),
                ],
                0.16,
                Some(2_600),
            ),
            Self::Outgoing => (&[(440.0, 0.0, 1.0)], 0.05, Some(4_000)),
            Self::Over => (&[(523.3, 0.0, 0.14), (392.0, 0.16, 0.26)], 0.08, None),
        }
    }
}

/// Plays a tune until it is dropped.
pub struct Tone {
    context: AudioContext,
    again: Option<IntervalHandle>,
}

impl Tone {
    /// `None` when the browser does not let the page make any sound yet.
    pub fn play(tune: Tune) -> Option<Self> {
        let context = AudioContext::new().ok()?;
        let (notes, gain, every) = tune.score();
        play(&context, notes, gain).ok()?;
        let again = every.and_then(|every| {
            let context = context.clone();
            set_interval_with_handle(
                move || {
                    let _ = play(&context, notes, gain);
                },
                Duration::from_millis(every),
            )
            .ok()
        });
        Some(Self { context, again })
    }

    /// Plays it once and cleans up afterwards.
    pub fn once(tune: Tune) {
        if let Some(tone) = Self::play(tune) {
            set_timeout(move || drop(tone), Duration::from_secs(1));
        }
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        if let Some(again) = self.again.take() {
            again.clear();
        }
        let _ = self.context.close();
    }
}

fn play(context: &AudioContext, notes: &[Note], loudness: f32) -> Result<(), JsValue> {
    let now = context.current_time() + 0.03;
    for &(pitch, start, length) in notes {
        let (voice, volume) = (context.create_oscillator()?, context.create_gain()?);
        voice.set_type(OscillatorType::Triangle);
        voice.frequency().set_value(pitch);
        let (from, to) = (now + start, now + start + length);
        // Without fading in and out it would click.
        volume.gain().set_value_at_time(0.0001, from)?;
        volume.gain().exponential_ramp_to_value_at_time(loudness, from + 0.02)?;
        volume.gain().exponential_ramp_to_value_at_time(0.0001, to)?;
        voice.connect_with_audio_node(&volume)?;
        volume.connect_with_audio_node(&context.destination())?;
        voice.start_with_when(from)?;
        voice.stop_with_when(to + 0.05)?;
    }
    Ok(())
}
