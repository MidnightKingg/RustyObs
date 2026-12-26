//! Mixing: each sound comes in at the pace of its own device, and goes out on one clock.
//!
//! A position is a number of samples since the clock began, at `RATE` a second. A device says when each
//! piece was recorded; its own clock runs a little fast or slow, so the pieces do not add up. A `Line`
//! stretches or squeezes them by a few thousandths, which nobody hears, instead of cutting or filling,
//! which everybody does.

use std::collections::VecDeque;

use crate::RATE;
use crate::project::LATEST;

pub type Frame = [f32; 2];

/// Further off than this, a piece is put where it belongs at once: the device slept, or it is another one.
const LOST: i64 = RATE as i64 / 20;
/// What a line keeps at most, if nobody takes it: as much as a sound can be put later, and a little more.
const MOST: usize = RATE as usize * (LATEST as usize / 1000 + 2);
/// The strongest it is stretched.
const STRETCH: f64 = 0.004;

/// How punctual a sound was since it was last looked at.
#[derive(Default)]
struct Watch {
    since: i64,
    came: u32,
    late: u32,
    /// The latest was this much too late.
    worst: i64,
    /// How many times in a row it was no good.
    bad: u32,
}

/// One sound on its way to the mixer.
#[derive(Default)]
pub struct Line {
    waiting: VecDeque<Frame>,
    /// The position of the first that waits.
    start: i64,
    running: bool,
    /// The last four that came, to draw a curve through, and how far along it the next one is.
    curve: [Frame; 4],
    along: f64,
    /// How far behind the clock the line is, evened out.
    behind: f64,
    /// Up to where it was taken.
    taken: i64,
    watch: Watch,
    /// How much later than its device says a sound counts as recorded.
    delay: i64,
    /// What comes next is put exactly where it belongs.
    cut: bool,
}

impl Line {
    fn end(&self) -> i64 {
        self.start + self.waiting.len() as i64
    }

    /// How many samples are there.
    pub fn waits(&self) -> usize {
        self.waiting.len()
    }

    /// `piece` was recorded from position `at` on.
    pub fn feed(&mut self, piece: &[Frame], at: i64) {
        let at = at + self.delay(at);
        let off = at - self.end();
        if !self.running || self.cut || off.abs() > LOST {
            self.jump(at);
        } else {
            self.behind += (off as f64 - self.behind) * 0.05;
        }
        let step = 1.0 / (1.0 + (self.behind / f64::from(RATE) * 2.0).clamp(-STRETCH, STRETCH));
        for &frame in piece {
            self.curve.rotate_left(1);
            // One that is no number would stay in the filters, and nothing would be heard any more.
            self.curve[3] = frame.map(|v| if v.is_finite() { v } else { 0.0 });
            while self.along < 1.0 {
                self.waiting.push_back(between(&self.curve, self.along as f32));
                self.along += step;
            }
            self.along -= 1.0;
        }
        if self.waiting.len() > MOST {
            let extra = self.waiting.len() - MOST;
            self.waiting.drain(..extra);
            self.start += extra as i64;
        }
    }

    /// Some devices deliver so late, or have such a wrong clock, that nothing they bring would be heard. If
    /// that goes on for three seconds, all they bring counts as recorded later.
    /// shortcut: it stays so until the device is opened anew. Take it back if devices turn out to recover.
    fn delay(&mut self, at: i64) -> i64 {
        let late = self.taken - (at + self.delay);
        let watch = &mut self.watch;
        watch.came += 1;
        watch.late += u32::from(late > 0);
        watch.worst = watch.worst.max(late);
        if self.taken - watch.since >= i64::from(RATE) {
            let bad = if watch.late * 4 > watch.came { watch.bad + 1 } else { 0 };
            let worst = watch.worst;
            *watch = Watch { since: self.taken, bad: bad % 3, ..Watch::default() };
            if bad == 3 {
                self.delay += worst + i64::from(RATE) / 100;
                // At once, not little by little.
                self.running = false;
            }
        }
        self.delay
    }

    /// Goes on at `at`: with silence up to there, or without what was to come after it.
    fn jump(&mut self, at: i64) {
        let gap = at - self.end();
        if !self.running || self.waiting.is_empty() || gap > MOST as i64 || at <= self.start {
            self.waiting.clear();
            self.start = at;
        } else if gap > 0 {
            self.waiting.extend(std::iter::repeat_n([0.0; 2], gap as usize));
        } else {
            self.waiting.truncate((at - self.start) as usize);
        }
        (self.running, self.cut, self.behind, self.along) = (true, false, 0.0, 0.0);
    }

    /// Forgets what is to be heard from position `at` on: a player was paused, or goes on somewhere else.
    pub fn cut(&mut self, at: i64) {
        self.waiting.truncate((at - self.start).max(0) as usize);
        self.cut = true;
    }

    /// The sound from position `from` on; silence where there is none.
    pub fn take(&mut self, from: i64, out: &mut [Frame]) {
        let late = (from - self.start).clamp(0, self.waiting.len() as i64);
        self.waiting.drain(..late as usize);
        self.start += late;
        for (at, frame) in (from..).zip(out.iter_mut()) {
            *frame = if at < self.start || self.waiting.is_empty() {
                [0.0; 2]
            } else {
                self.start += 1;
                self.waiting.pop_front().unwrap_or_default()
            };
        }
        if self.waiting.is_empty() {
            self.start = self.start.max(from + 1);
        }
        self.taken = from + out.len() as i64;
    }
}

/// On a smooth curve through the four, from the second (0) to the third (1).
fn between(four: &[Frame; 4], t: f32) -> Frame {
    std::array::from_fn(|side| {
        let [a, b, c, d] = four.map(|frame| frame[side]);
        let slope = (c - a) / 2.0;
        let bend = a - 2.5 * b + 2.0 * c - d / 2.0;
        let twist = (d - a) / 2.0 + 1.5 * (b - c);
        ((twist * t + bend) * t + slope) * t + b
    })
}

/// How loud an input goes into the mix. A change is spread over a block: a jump would click.
#[derive(Default)]
pub struct Gain(f32);

impl Gain {
    /// Makes `block` as loud as it should be, on the way to `target`, and returns how loud its loudest
    /// samples are then, left and right.
    pub fn apply(&mut self, block: &mut [Frame], target: f32) -> Frame {
        let step = (target - self.0) / block.len().max(1) as f32;
        let mut peak: Frame = [0.0; 2];
        for frame in block {
            self.0 += step;
            for (sample, peak) in frame.iter_mut().zip(&mut peak) {
                *sample *= self.0;
                *peak = peak.max(sample.abs());
            }
        }
        self.0 = target;
        peak
    }
}

pub fn add(mix: &mut [Frame], block: &[Frame]) {
    for (to, from) in mix.iter_mut().zip(block) {
        (to[0], to[1]) = (to[0] + from[0], to[1] + from[1]);
    }
}

/// Left and right as they are wanted: both sides alike, and one of them quieter.
pub fn set_sides(block: &mut [Frame], balance: f32, mono: bool) {
    if !mono && balance == 0.5 {
        return;
    }
    let (left, right) = ((2.0 - 2.0 * balance).min(1.0), (2.0 * balance).min(1.0));
    for [l, r] in block {
        if mono {
            (*l, *r) = ((*l + *r) / 2.0, (*l + *r) / 2.0);
        }
        (*l, *r) = (*l * left, *r * right);
    }
}

/// Decibels of a sample's height, -60 for silence.
pub fn decibels(peak: f32) -> f32 {
    if peak > 0.001 { 20.0 * peak.log10() } else { -60.0 }
}

pub fn from_decibels(db: f32) -> f32 {
    if db <= -60.0 { 0.0 } else { 10f32.powf(db / 20.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(at: f64) -> Frame {
        let value = (at * 440.0 * std::f64::consts::TAU / f64::from(RATE)).sin() as f32;
        [value, -value]
    }

    /// The largest step from one sample to the next: a click is a large one.
    fn roughest(sound: &[Frame]) -> f32 {
        sound.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn what_was_not_heard_yet_is_cut_off_and_goes_on_exactly_where_it_should() {
        let mut line = Line::default();
        line.feed(&[[1.0; 2]; 4800], 0);
        line.cut(2000);
        // Too little to be put right at once if it was a device.
        line.feed(&[[2.0; 2]; 1000], 2100);
        let mut out = [[0.0; 2]; 3200];
        line.take(0, &mut out);
        let count = |value: f32| out.iter().filter(|f| (f[0] - value).abs() < 0.01).count() as i64;
        assert!((count(1.0) - 2000).abs() < 4 && (count(2.0) - 1000).abs() < 4 && (count(0.0) - 200).abs() < 8, "{} {} {}", count(1.0), count(2.0), count(0.0));
        assert!(out[2105..3090].iter().all(|f| f[0] > 1.9));
    }

    #[test]
    fn a_device_with_a_fast_or_slow_clock_stays_in_time_without_a_click() {
        for speed in [0.9992, 1.0, 1.0008] {
            let mut line = Line::default();
            let (mut heard, mut sent) = (Vec::new(), 0usize);
            // Two minutes: without steering, 0.08 % would be 96 ms off by then.
            for block in 0..12_000i64 {
                let now = block * 480;
                while (sent as f64 / speed) < (now + 1440) as f64 {
                    let piece: Vec<Frame> = (sent..sent + 480).map(|n| tone(n as f64 / speed)).collect();
                    line.feed(&piece, (sent as f64 / speed) as i64);
                    sent += 480;
                }
                let mut out = [[0.0; 2]; 480];
                line.take(now, &mut out);
                heard.extend(out);
            }
            let end = &heard[heard.len() - 48_000..];
            assert!(roughest(end) < 0.0605, "{speed}: a step of {}", roughest(end));
            // As far along as it should be, within 5 ms: the tone at the right moment, whatever its phase.
            let started = heard.len() as i64;
            assert!((line.end() - started - 1440).abs() < 480 + 240, "{speed}: {} samples ahead", line.end() - started);
        }
    }

    #[test]
    fn what_did_not_come_is_silent_and_what_comes_after_is_in_its_place() {
        let mut line = Line::default();
        line.feed(&[[0.5; 2]; 480], 1000);
        let mut out = [[9.0; 2]; 960];
        line.take(700, &mut out);
        assert!(out[..300].iter().all(|f| *f == [0.0; 2]));
        assert_eq!(out[310], [0.5; 2]);
        assert!(out[780..].iter().all(|f| *f == [0.0; 2]));
        // The device slept for a second.
        line.feed(&[[0.25; 2]; 480], 49_000);
        line.take(48_990, &mut out);
        assert_eq!((out[9], out[14]), ([0.0; 2], [0.25; 2]));
        // It comes from before what was taken: too late for anyone.
        line.feed(&[[1.0; 2]; 480], 49_000);
        line.take(60_000, &mut out);
        assert_eq!(out[0], [0.0; 2]);
    }

    #[test]
    fn a_device_that_is_always_too_late_is_heard_all_the_same() {
        for late in [30i64, 65, 80, 400, -20_000] {
            let mut line = Line::default();
            let mut silent = 0;
            // What is recorded at `n` comes `late` milliseconds after that, and 60 ms are waited for.
            for n in 0..1000i64 {
                line.feed(&[[0.5; 2]; 480], n * 480);
                let mut out = [[0.0; 2]; 480];
                line.take((n + 1) * 480 + (late - 60) * 48, &mut out);
                silent += usize::from(n >= 500 && out.iter().any(|f| f[0] < 0.4));
            }
            // A clock that is ahead by 20 seconds is not a late one: that sound is to come.
            assert!(if late < 0 { silent == 500 } else { silent == 0 }, "{late} ms: {silent} of 500 with holes");
        }
    }

    #[test]
    fn a_device_that_stalled_once_goes_back_to_its_place() {
        let mut line = Line::default();
        for n in 0..1000i64 {
            // For a second nothing comes, then all at once.
            match n {
                300..400 => {}
                400 => (300..=400).for_each(|m| line.feed(&[[0.5; 2]; 480], m * 480)),
                _ => line.feed(&[[0.5; 2]; 480], n * 480),
            }
            line.take((n + 1) * 480 - 1440, &mut [[0.0; 2]; 480]);
        }
        assert_eq!(line.delay, 0);
    }

    #[test]
    fn nobody_listening_costs_no_memory() {
        let mut line = Line::default();
        for n in 0..1000 {
            line.feed(&[[0.1; 2]; 480], n * 480);
        }
        assert!(line.waiting.len() <= MOST);
        let mut out = [[0.0; 2]; 10];
        line.take(1000 * 480 - 100, &mut out);
        assert!((out[5][0] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_new_volume_comes_without_a_step() {
        let (mut gain, mut block) = (Gain(1.0), [[1.0, 0.5]; 480]);
        let peak = gain.apply(&mut block, 0.0);
        assert!(roughest(&block) < 0.01 && block[479][0].abs() < 1e-5);
        assert!(peak[0] > 0.99 && peak[1] < 0.5);
        assert_eq!(gain.apply(&mut [[1.0; 2]; 480], 0.0), [0.0; 2]);
    }

    #[test]
    fn a_sound_can_be_on_one_side() {
        let on = |balance, mono| {
            let mut block = [[1.0, 0.5]];
            set_sides(&mut block, balance, mono);
            block[0]
        };
        assert_eq!([on(0.5, false), on(0.5, true), on(0.0, false), on(1.0, true), on(0.75, false)], [[1.0, 0.5], [0.75, 0.75], [1.0, 0.0], [0.0, 0.75], [0.5, 0.5]]);
    }

    #[test]
    fn a_sound_can_be_put_seconds_later() {
        let mut line = Line::default();
        let mut out = [[0.0; 2]; 480];
        for n in 0..2100i64 {
            // 20 seconds, the most there can be.
            line.feed(&[[0.5; 2]; 480], (n + 2000) * 480);
            line.take((n - 6) * 480, &mut out);
            assert_eq!(out[240][0], if n >= 2006 { 0.5 } else { 0.0 }, "{n}");
        }
    }

    #[test]
    fn decibels_and_back() {
        assert_eq!((decibels(1.0), decibels(0.0), from_decibels(-60.0)), (0.0, -60.0, 0.0));
        assert!((decibels(from_decibels(-12.0)) + 12.0).abs() < 1e-4);
    }
}
