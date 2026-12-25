//! What filters do to a sound.

use std::collections::HashMap;

use nnnoiseless::DenoiseState;

use crate::RATE;
use crate::filter::{Filter, Kind};
use crate::mix::{Frame, from_decibels};
use crate::project::Id;

/// Takes noise out of so many samples at once, and only of so many.
const DENOISED: usize = DenoiseState::FRAME_SIZE;
/// Where the equalizer's low tones end, the middle of its middle ones, and where its high ones begin, in Hz.
const BANDS: [f32; 3] = [400.0, 1600.0, 6000.0];

/// What a filter remembers from one piece of sound to the next.
#[derive(Default)]
struct Memory {
    /// How loud it was, evened out.
    level: f32,
    /// How much is let through now.
    gain: f32,
    open: bool,
    /// For how many more samples a gate stays open.
    held: f32,
    /// The last two that came in and that went out, for each band.
    bands: [[Frame; 4]; 3],
    denoise: Option<[Box<DenoiseState<'static>>; 2]>,
}

/// The filters of one sound.
#[derive(Default)]
pub struct Chain(HashMap<Id, (&'static str, Memory)>);

/// How far a level goes to a new one with each sample, to be nearly there after `millis`.
fn speed(millis: f32) -> f32 {
    1.0 - (-1000.0 / (millis.max(0.01) * RATE as f32)).exp()
}

fn decibels(level: f32) -> f32 {
    20.0 * level.max(1e-6).log10()
}

fn loudest(frame: Frame) -> f32 {
    frame[0].abs().max(frame[1].abs())
}

/// How a band of the equalizer weighs what came in and what went out: now, one and two samples ago. After the
/// well-known formulas for a shelf at each end and a bell in the middle.
fn weights(band: usize, db: f32) -> ([f32; 3], [f32; 2]) {
    let a = 10f32.powf(db / 40.0);
    let (sin, cos) = (std::f32::consts::TAU * BANDS[band] / RATE as f32).sin_cos();
    let wide = sin / std::f32::consts::SQRT_2;
    let (b, a) = if band == 1 {
        ([1.0 + wide * a, -2.0 * cos, 1.0 - wide * a], [1.0 + wide / a, -2.0 * cos, 1.0 - wide / a])
    } else {
        // The high shelf is the low one seen in a mirror.
        let (cos, m) = if band == 0 { (cos, 1.0) } else { (-cos, -1.0) };
        let (up, down, bend) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * wide);
        ([a * (up - down * cos + bend), m * 2.0 * a * (down - up * cos), a * (up - down * cos - bend)], [up + down * cos + bend, m * -2.0 * (down + up * cos), up + down * cos - bend])
    };
    (b.map(|b| b / a[0]), [a[1] / a[0], a[2] / a[0]])
}

impl Memory {
    /// Follows how loud it is: up at one speed, down at another.
    fn follow(&mut self, now: f32, attack: f32, release: f32) -> f32 {
        self.level += (now - self.level) * if now > self.level { attack } else { release };
        self.level
    }

    /// Goes towards `target` in steps of at most this much. A jump would click.
    fn slide(&mut self, target: f32, up: f32, down: f32) -> f32 {
        self.gain = if target > self.gain { target.min(self.gain + up) } else { target.max(self.gain - down) };
        self.gain
    }

    fn run(&mut self, kind: &Kind, block: &mut [Frame], beside: Option<&[Frame]>) {
        let scale = |frame: &mut Frame, by: f32| frame.iter_mut().for_each(|s| *s *= by);
        let samples = |millis: f32| (millis * RATE as f32 / 1000.0).max(1.0);
        match *kind {
            Kind::Gain { db } => block.iter_mut().for_each(|f| scale(f, 10f32.powf(db / 20.0))),
            Kind::Invert => block.iter_mut().for_each(|f| scale(f, -1.0)),
            Kind::Gate { open, close, attack, hold, release } => {
                let (open, close) = (from_decibels(open), from_decibels(close.min(open)));
                let (up, down) = (1.0 / samples(attack), 1.0 / samples(release));
                let fall = speed(20.0);
                for frame in block {
                    let level = self.follow(loudest(*frame), 1.0, fall);
                    if level > open {
                        self.open = true;
                    }
                    if level >= close {
                        self.held = samples(hold);
                    } else {
                        self.held -= 1.0;
                        self.open &= self.held > 0.0;
                    }
                    let gain = self.slide(f32::from(u8::from(self.open)), up, down);
                    scale(frame, gain);
                }
            }
            Kind::Expander { ratio, threshold, attack, release, gain } => {
                let (up, down, out) = (speed(attack), speed(release), 10f32.powf(gain / 20.0));
                for frame in block {
                    let below = (decibels(self.follow(loudest(*frame), up, down)) - threshold).min(0.0);
                    scale(frame, 10f32.powf((below * (ratio - 1.0)).max(-96.0) / 20.0) * out);
                }
            }
            Kind::Compressor { ratio, threshold, attack, release, gain, .. } => {
                let (up, down, out) = (speed(attack), speed(release), 10f32.powf(gain / 20.0));
                for (n, frame) in block.iter_mut().enumerate() {
                    let heard = beside.map_or(*frame, |b| b.get(n).copied().unwrap_or_default());
                    let above = (decibels(self.follow(loudest(heard), up, down)) - threshold).max(0.0);
                    scale(frame, 10f32.powf(above * (1.0 / ratio.max(1.0) - 1.0) / 20.0) * out);
                }
            }
            Kind::Limiter { threshold, release } => {
                let (most, down) = (10f32.powf(threshold / 20.0), speed(release));
                for frame in block {
                    // At once when it gets louder: nothing is ever above it.
                    let level = self.follow(loudest(*frame), 1.0, down);
                    scale(frame, (most / level.max(1e-6)).min(1.0));
                }
            }
            Kind::Equalizer { low, mid, high } => {
                for (band, db) in [low, mid, high].into_iter().enumerate() {
                    let (b, a) = weights(band, db);
                    let [x1, x2, y1, y2] = &mut self.bands[band];
                    for frame in block.iter_mut() {
                        let now = *frame;
                        *frame = std::array::from_fn(|s| b[0] * now[s] + b[1] * x1[s] + b[2] * x2[s] - a[0] * y1[s] - a[1] * y2[s]);
                        (*x2, *x1, *y2, *y1) = (*x1, now, *y1, *frame);
                    }
                }
            }
            Kind::Denoise => {
                let two = self.denoise.get_or_insert_with(|| [DenoiseState::new(), DenoiseState::new()]);
                for piece in block.as_chunks_mut::<DENOISED>().0 {
                    for (side, state) in two.iter_mut().enumerate() {
                        // It counts as Windows' old sounds do.
                        let from: [f32; DENOISED] = std::array::from_fn(|n| piece[n][side] * 32_768.0);
                        let mut to = [0.0; DENOISED];
                        state.process_frame(&mut to, &from);
                        piece.iter_mut().zip(to).for_each(|(frame, s)| frame[side] = s / 32_768.0);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Chain {
    /// Runs `block` through those of `filters` that are on. `beside` gives another sound as it came.
    pub fn run<'a>(&mut self, filters: &[Filter], block: &mut [Frame], beside: impl Fn(Id) -> Option<&'a [Frame]>) {
        self.0.retain(|id, (label, _)| filters.iter().any(|f| f.id == *id && f.on && f.kind.label() == *label));
        for filter in filters.iter().filter(|f| f.on) {
            let (_, memory) = self.0.entry(filter.id).or_insert_with(|| (filter.kind.label(), Memory::default()));
            let other = if let Kind::Compressor { beside: Some(id), .. } = filter.kind { beside(id) } else { None };
            memory.run(&filter.kind, block, other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a tone at so many Hz, this loud, through one filter; the height of what comes out in its
    /// second half.
    fn after(kind: Kind, hz: f32, height: f32) -> f32 {
        let sound: Vec<Frame> = (0..RATE).map(|n| [(n as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * height; 2]).collect();
        height_of(&through(&[kind], sound, None)[RATE as usize / 2..])
    }

    fn height_of(sound: &[Frame]) -> f32 {
        sound.iter().map(|f| loudest(*f)).fold(0.0, f32::max)
    }

    fn through(kinds: &[Kind], mut sound: Vec<Frame>, beside: Option<&[Frame]>) -> Vec<Frame> {
        let filters: Vec<Filter> = kinds.iter().zip(1..).map(|(kind, id)| Filter { id, name: String::new(), on: true, kind: kind.clone() }).collect();
        let mut chain = Chain::default();
        for (n, block) in sound.chunks_mut(480).enumerate() {
            chain.run(&filters, block, |_| beside.map(|b| &b[n * 480..(n + 1) * 480]));
        }
        sound
    }

    fn near(a: f32, b: f32) -> bool {
        (decibels(a) - decibels(b)).abs() < 0.6
    }

    #[test]
    fn a_gate_lets_speech_through_and_nothing_else() {
        let gate = Kind::Gate { open: -26.0, close: -32.0, attack: 25.0, hold: 200.0, release: 150.0 };
        assert!(near(after(gate.clone(), 440.0, 0.3), 0.3));
        assert_eq!(after(gate.clone(), 440.0, 0.01), 0.0);
        // It shuts after the pause that it waits, and without a click.
        let sound: Vec<Frame> = (0..RATE * 2).map(|n| [if n < RATE { 0.3 } else { 0.004 }; 2]).collect();
        let out = through(&[gate], sound, None);
        let at = |ms: usize| out[RATE as usize + ms * 48][0];
        assert!(at(150) == 0.004 && at(700) == 0.0, "{} {}", at(150), at(700));
        assert!(out[..RATE as usize - 1].windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.001));
    }

    #[test]
    fn what_is_too_loud_or_too_quiet_gets_more_so_or_less() {
        // 12 dB above the threshold: 3 of them are left.
        let squeeze = Kind::Compressor { ratio: 4.0, threshold: -18.0, attack: 1.0, release: 200.0, gain: 0.0, beside: None };
        assert!(near(after(squeeze.clone(), 440.0, from_decibels(-6.0)), from_decibels(-15.0)));
        assert!(near(after(squeeze, 440.0, from_decibels(-30.0)), from_decibels(-30.0)));
        // 10 dB below it: twice as far.
        let widen = Kind::Expander { ratio: 2.0, threshold: -20.0, attack: 1.0, release: 200.0, gain: 6.0 };
        assert!(near(after(widen.clone(), 440.0, from_decibels(-30.0)), from_decibels(-34.0)));
        assert!(near(after(widen, 440.0, from_decibels(-10.0)), from_decibels(-4.0)));
        assert!(after(Kind::Limiter { threshold: -6.0, release: 60.0 }, 440.0, 3.0) <= from_decibels(-6.0) + 1e-4);
        assert!(near(after(Kind::Gain { db: -12.0 }, 440.0, 0.5), 0.125));
        assert_eq!(through(&[Kind::Invert], vec![[0.25, -0.5]; 480], None)[0], [-0.25, 0.5]);
    }

    #[test]
    fn music_gives_way_to_speech() {
        let duck = Kind::Compressor { ratio: 32.0, threshold: -40.0, attack: 5.0, release: 100.0, gain: 0.0, beside: Some(9) };
        let speech: Vec<Frame> = (0..RATE).map(|n| [if n > RATE / 2 { 0.5 } else { 0.0 }; 2]).collect();
        let out = through(&[duck], vec![[0.2; 2]; RATE as usize], Some(&speech));
        assert!(near(out[RATE as usize / 2 - 10][0], 0.2) && out[RATE as usize - 1][0] < 0.005);
    }

    #[test]
    fn the_equalizer_changes_its_band_and_leaves_the_rest() {
        let set = |low, mid, high| Kind::Equalizer { low, mid, high };
        for hz in [60.0, 2000.0, 14_000.0] {
            assert!(near(after(set(0.0, 0.0, 0.0), hz, 0.5), 0.5), "{hz}");
        }
        assert!(near(after(set(-12.0, 0.0, 0.0), 40.0, 0.5), 0.125) && near(after(set(-12.0, 0.0, 0.0), 14_000.0, 0.5), 0.5));
        assert!(near(after(set(0.0, 0.0, 6.0), 18_000.0, 0.25), 0.5) && near(after(set(0.0, 0.0, 6.0), 100.0, 0.5), 0.5));
        assert!(near(after(set(0.0, -12.0, 0.0), 1600.0, 0.5), 0.125));
    }

    #[test]
    fn noise_is_taken_out() {
        let mut seed = 0x9E37_79B9u32;
        let noise: Vec<Frame> = (0..RATE * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                [(seed as f32 / u32::MAX as f32 - 0.5) * 0.1; 2]
            })
            .collect();
        let power = |s: &[Frame]| (s[RATE as usize * 3..].iter().map(|f| f[0] * f[0]).sum::<f32>() / RATE as f32).sqrt();
        let quiet = through(&[Kind::Denoise], noise.clone(), None);
        assert!(power(&quiet) < power(&noise) / 10.0, "{} of {}", power(&quiet), power(&noise));
    }
}
