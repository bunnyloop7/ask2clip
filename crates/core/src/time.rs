//! Milliseconds to frames and audio samples (docs/02 §3.2, §6.1, §6.2). Integers only, so every
//! platform and the TypeScript side get the same numbers.

const SAMPLE_RATE: u128 = 48_000;
/// Longest wait for the first frame of a precise cut before the frame on screen is kept instead.
const MAX_GAP_MS: u64 = 100;

/// One of the frame rates that an output can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    num: u32,
    den: u32,
}

impl FrameRate {
    /// From slow to fast.
    pub const ALL: [Self; 8] = [
        Self::of(24_000, 1001),
        Self::of(24, 1),
        Self::of(25, 1),
        Self::of(30_000, 1001),
        Self::of(30, 1),
        Self::of(50, 1),
        Self::of(60_000, 1001),
        Self::of(60, 1),
    ];

    const fn of(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    /// `None` if `num/den` is not an allowed rate.
    pub fn new(num: u32, den: u32) -> Option<Self> {
        Self::nearest(num, den).filter(|rate| rate.distance(num, den) == 0)
    }

    /// The closest allowed rate, the slower one if two are equally close. `None` for an unknown
    /// rate such as `0/0`.
    pub fn nearest(num: u32, den: u32) -> Option<Self> {
        if num == 0 || den == 0 {
            return None;
        }
        Self::ALL.into_iter().min_by(|a, b| {
            let left = a.distance(num, den) * u128::from(b.den);
            left.cmp(&(b.distance(num, den) * u128::from(a.den)))
        })
    }

    fn distance(self, num: u32, den: u32) -> u128 {
        (u128::from(num) * u128::from(self.den)).abs_diff(u128::from(self.num) * u128::from(den))
    }

    pub fn num(self) -> u32 {
        self.num
    }

    pub fn den(self) -> u32 {
        self.den
    }

    /// Frames in a clip of this length, rounded half up, at least one.
    pub fn frames(self, length_ms: u64) -> u64 {
        self.frames_us(length_ms.saturating_mul(1000))
    }

    /// [`Self::frames`] for a length in microseconds.
    pub fn frames_us(self, length_us: u64) -> u64 {
        let second = 1_000_000 * u128::from(self.den);
        let doubled = 2 * u128::from(length_us) * u128::from(self.num);
        saturate((doubled + second) / (2 * second)).max(1)
    }

    /// The 48 kHz sample at which frame number `frame` of the whole output starts. A clip gets the
    /// samples between its first frame and the first frame of the next clip, so that rounding
    /// errors do not add up.
    pub fn sample_at(self, frame: u64) -> u64 {
        let num = u128::from(self.num);
        let doubled = 2 * u128::from(frame) * SAMPLE_RATE * u128::from(self.den);
        saturate((doubled + num) / (2 * num))
    }
}

fn saturate(value: u128) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// How fast the saved file plays, in percent of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speed(u32);

impl Speed {
    pub const NORMAL: Self = Self(100);

    /// `None` for a speed that is not offered. FFmpeg changes the tempo of sound only from half to
    /// twice the speed in one step.
    pub fn new(pct: u32) -> Option<Self> {
        [50, 75, 100, 125, 150, 200]
            .contains(&pct)
            .then_some(Self(pct))
    }

    pub fn pct(self) -> u32 {
        self.0
    }

    /// The speed as a factor, such as `0.75` or `2`.
    pub fn factor(self) -> f64 {
        f64::from(self.0) / 100.0
    }

    /// How long `length` of the source lasts in the saved file, rounded half up.
    pub fn output_length(self, length: u64) -> u64 {
        let pct = u128::from(self.0);
        saturate((u128::from(length) * 200 + pct) / (2 * pct))
    }
}

/// How long the saved file fades in at the start and out at the end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fade(u32);

impl Fade {
    pub const NONE: Self = Self(0);
    pub const MS_500: Self = Self(500);
    pub const MS_1000: Self = Self(1000);

    /// `None` for a length that is not offered.
    pub fn new(ms: u32) -> Option<Self> {
        [Self::NONE, Self::MS_500, Self::MS_1000]
            .into_iter()
            .find(|fade| fade.0 == ms)
    }

    pub fn ms(self) -> u32 {
        self.0
    }

    /// How long each end fades in a file of `output_us`: at most a third of it, so that the two
    /// ends never meet.
    pub fn effective_us(self, output_us: u64) -> u64 {
        (u64::from(self.0) * 1000).min(output_us / 3)
    }
}

/// A change of speed. The picture gets the constant frame rate of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retime {
    pub speed: Speed,
    pub rate: FrameRate,
}

impl Retime {
    /// `None` at normal speed. An unknown rate becomes 30 frames per second.
    pub fn new(speed: Speed, (num, den): (u32, u32)) -> Option<Self> {
        let rate = FrameRate::nearest(num, den).unwrap_or(FrameRate::of(30, 1));
        (speed != Speed::NORMAL).then_some(Self { speed, rate })
    }
}

/// The length of one tick of a stream in seconds, as a fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeBase {
    pub num: u32,
    pub den: u32,
}

impl TimeBase {
    /// Rounded down.
    fn micros(self, ticks: i64) -> i128 {
        (i128::from(ticks) * i128::from(self.num) * 1_000_000).div_euclid(i128::from(self.den))
    }

    fn is_before(self, ticks: i64, ms: u64) -> bool {
        i128::from(ticks) * i128::from(self.num) * 1000 < i128::from(ms) * i128::from(self.den)
    }
}

/// A frame that will be shown, in ticks of its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceFrame {
    pub pts: i64,
    pub duration: i64,
}

/// How to cut a clip out of a local file with exact frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreciseCut {
    /// Where to seek, counted from the start of the container.
    pub seek_us: u64,
    pub frames: u64,
    pub length_us: u64,
    /// Set if the source shows one frame for so long that the cut starts in the middle of it.
    pub held: Option<HeldFrame>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFrame {
    /// Time to remove between the seek position and the start of the clip.
    pub skip_us: u64,
    /// The output gets a constant frame rate.
    pub rate: FrameRate,
}

/// The frame that a player shows at some time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownFrame {
    pub time_us: i64,
    pub end_us: i64,
}

/// The last frame that is not later than `at_ms`, the first one if there is none. The order of
/// `frames` does not matter.
pub fn frame_on_screen(frames: &[SourceFrame], base: TimeBase, at_ms: u64) -> Option<ShownFrame> {
    if base.den == 0 {
        return None;
    }
    // Compared in ticks, because rounded times would move a frame across `at_ms`.
    let is_reached = |frame: &&SourceFrame| {
        i128::from(frame.pts) * i128::from(base.num) * 1000
            <= i128::from(at_ms) * i128::from(base.den)
    };
    let frame = frames
        .iter()
        .filter(is_reached)
        .max_by_key(|frame| frame.pts)
        .or_else(|| frames.iter().min_by_key(|frame| frame.pts))?;
    let micros = |ticks| i64::try_from(base.micros(ticks)).ok();
    Some(ShownFrame {
        time_us: micros(frame.pts)?,
        end_us: micros(frame.pts.saturating_add(frame.duration))?,
    })
}

/// Picks the frames from `in_ms` up to but not including `out_ms`. The order of `frames` does not
/// matter. `None` if the source shows nothing in that range.
pub fn precise_cut(
    mut frames: Vec<SourceFrame>,
    base: TimeBase,
    container_start_us: i64,
    average_rate: (u32, u32),
    (in_ms, out_ms): (u64, u64),
) -> Option<PreciseCut> {
    if base.den == 0 || in_ms >= out_ms {
        return None;
    }
    frames.sort_unstable_by_key(|frame| frame.pts);
    let last = frames.last()?;
    let end = last.pts.saturating_add(last.duration);
    let first = frames.partition_point(|frame| base.is_before(frame.pts, in_ms));
    let next = frames.partition_point(|frame| base.is_before(frame.pts, out_ms));
    let seek_us = |frame: &SourceFrame| {
        micros((base.micros(frame.pts) - i128::from(container_start_us)).max(0))
    };

    let starts_late = frames
        .get(first)
        .is_none_or(|frame| !base.is_before(frame.pts, in_ms + MAX_GAP_MS + 1));
    let on_screen = first.checked_sub(1).map(|i| &frames[i]);
    if let Some(frame) = on_screen
        && starts_late
    {
        if first == frames.len() && base.is_before(end, in_ms + 1) {
            return None;
        }
        let rate = FrameRate::new(average_rate.0, average_rate.1).unwrap_or(FrameRate::of(30, 1));
        return Some(PreciseCut {
            seek_us: seek_us(frame),
            frames: rate.frames(out_ms - in_ms),
            length_us: (out_ms - in_ms) * 1000,
            held: Some(HeldFrame {
                skip_us: micros(i128::from(in_ms) * 1000 - base.micros(frame.pts)),
                rate,
            }),
        });
    }

    let kept = frames.get(first..next).filter(|kept| !kept.is_empty())?;
    let end = frames.get(next).map_or(end, |frame| frame.pts);
    Some(PreciseCut {
        seek_us: seek_us(&kept[0]),
        frames: kept.len() as u64,
        length_us: micros(base.micros(end - kept[0].pts)),
        held: None,
    })
}

fn micros(value: i128) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn nearest_rates() {
        let nearest = |num, den| FrameRate::nearest(num, den).map(|r| (r.num, r.den));
        assert_eq!(nearest(30_000, 1001), Some((30_000, 1001)));
        assert_eq!(nearest(60_000, 2002), Some((30_000, 1001)));
        assert_eq!(nearest(15, 1), Some((24_000, 1001)));
        assert_eq!(nearest(120, 1), Some((60, 1)));
        assert_eq!(nearest(90_000, 1), Some((60, 1)));
        assert_eq!(nearest(49, 2), Some((24, 1)));
        assert_eq!(nearest(40, 1), Some((30, 1)));
        assert_eq!(nearest(0, 0), None);
        assert_eq!(nearest(30, 0), None);
        assert_eq!(nearest(u32::MAX, 1), Some((60, 1)));

        assert_eq!(FrameRate::new(50, 2), FrameRate::new(25, 1));
        assert!(FrameRate::new(25, 1).is_some());
        assert_eq!(FrameRate::new(2997, 100), None);
        assert_eq!(FrameRate::new(0, 0), None);
    }

    #[test]
    fn a_speed_scales_the_length() {
        for pct in [0, 25, 99, 101, 250, u32::MAX] {
            assert_eq!(Speed::new(pct), None, "{pct}");
        }
        let speed = |pct| Speed::new(pct).unwrap();
        assert_eq!(speed(100), Speed::NORMAL);
        assert_eq!(speed(200).output_length(5000), 2500);
        assert_eq!(speed(50).output_length(5000), 10_000);
        assert_eq!(speed(150).output_length(1000), 667);
        assert_eq!(speed(75).output_length(1), 1);
        assert_eq!(Speed::NORMAL.output_length(u64::MAX), u64::MAX);
        assert_eq!(speed(75).factor().to_string(), "0.75");
        assert_eq!(speed(200).factor().to_string(), "2");

        let rate = |average| Retime::new(speed(200), average).map(|r| (r.rate.num, r.rate.den));
        assert_eq!(rate((60_000, 1001)), Some((60_000, 1001)));
        assert_eq!(rate((0, 0)), Some((30, 1)));
        assert_eq!(Retime::new(Speed::NORMAL, (30, 1)), None);
    }

    #[test]
    fn a_fade_takes_at_most_a_third_of_the_file_at_each_end() {
        for ms in [1, 250, 499, 501, 999, 1500, u32::MAX] {
            assert_eq!(Fade::new(ms), None, "{ms}");
        }
        assert_eq!(Fade::new(0), Some(Fade::NONE));
        assert_eq!(Fade::new(500), Some(Fade::MS_500));
        assert_eq!(Fade::new(1000), Some(Fade::MS_1000));
        assert_eq!(Fade::default(), Fade::NONE);
        assert_eq!(Fade::MS_500.ms(), 500);

        assert_eq!(Fade::NONE.effective_us(10_000_000), 0);
        assert_eq!(Fade::MS_500.effective_us(10_000_000), 500_000);
        assert_eq!(Fade::MS_1000.effective_us(10_000_000), 1_000_000);
        assert_eq!(Fade::MS_500.effective_us(500_000), 166_666);
        assert_eq!(Fade::MS_1000.effective_us(1_500_000), 500_000);
        assert_eq!(Fade::MS_1000.effective_us(0), 0);
    }

    /// 30 frames per second in ticks of 1/15360 s, from 0 to 2 seconds.
    const BASE: TimeBase = TimeBase {
        num: 1,
        den: 15_360,
    };
    fn steady() -> Vec<SourceFrame> {
        let frame = |i: i64| SourceFrame {
            pts: i * 512,
            duration: 512,
        };
        (0..60).map(frame).collect()
    }

    fn cut(frames: Vec<SourceFrame>, range: (u64, u64)) -> Option<PreciseCut> {
        precise_cut(frames, BASE, 0, (30, 1), range)
    }

    fn direct(seek_us: u64, frames: u64, length_us: u64) -> Option<PreciseCut> {
        Some(PreciseCut {
            seek_us,
            frames,
            length_us,
            held: None,
        })
    }

    #[test]
    fn precise_cuts_keep_the_frames_in_range() {
        assert_eq!(cut(steady(), (0, 1000)), direct(0, 30, 1_000_000));
        assert_eq!(
            cut(steady(), (1000, 2000)),
            direct(1_000_000, 30, 1_000_000)
        );
        assert_eq!(cut(steady(), (510, 1010)), direct(533_333, 15, 500_000));
        assert_eq!(cut(steady(), (1500, 2500)), direct(1_500_000, 15, 500_000));
        assert_eq!(cut(steady(), (2000, 2500)), None);
        assert_eq!(cut(Vec::new(), (0, 1000)), None);
        assert_eq!(cut(steady(), (1000, 1000)), None);

        let mut shuffled = steady();
        shuffled.reverse();
        assert_eq!(cut(shuffled, (510, 1010)), cut(steady(), (510, 1010)));
    }

    #[test]
    fn seek_positions_count_from_the_start_of_the_container() {
        let cut = |start| precise_cut(steady(), BASE, start, (30, 1), (510, 1010)).unwrap();
        assert_eq!(cut(500_000).seek_us, 33_333);
        assert_eq!(cut(-21_333).seek_us, 554_666);
        assert_eq!(cut(533_334).seek_us, 0);
    }

    #[test]
    fn long_still_pictures_are_kept() {
        let slides = || {
            [(0, 15_360), (15_360, 7680), (23_040, 7680)]
                .map(|(pts, duration)| SourceFrame { pts, duration })
                .to_vec()
        };
        let held = |seek_us, skip_us, frames, length_us| {
            let rate = FrameRate::of(30, 1);
            let held = Some(HeldFrame { skip_us, rate });
            Some(PreciseCut {
                seek_us,
                frames,
                length_us,
                held,
            })
        };
        assert_eq!(cut(slides(), (400, 1400)), held(0, 400_000, 30, 1_000_000));
        assert_eq!(cut(slides(), (100, 700)), held(0, 100_000, 18, 600_000));
        assert_eq!(
            cut(slides(), (1600, 2000)),
            held(1_500_000, 100_000, 12, 400_000)
        );
        assert_eq!(cut(slides(), (2000, 2500)), None);
        assert_eq!(cut(slides(), (900, 1500)), direct(1_000_000, 1, 500_000));
        assert_eq!(cut(slides(), (899, 1500)), held(0, 899_000, 18, 601_000));

        let rate = |average| precise_cut(slides(), BASE, 0, average, (400, 1400)).unwrap();
        assert_eq!(rate((25, 1)).frames, 25);
        assert_eq!(rate((3, 2)).frames, 30);

        let late = slides().split_off(1);
        assert_eq!(cut(late, (0, 1500)), direct(1_000_000, 1, 500_000));
    }

    proptest! {
        #[test]
        fn frames_and_samples_are_at_most_half_a_step_off(
            length_ms in 500u64..=360_000_000, frame in 0u64..=21_600_000, i in 0usize..8,
        ) {
            let rate = FrameRate::ALL[i];
            let (num, den) = (i128::from(rate.num), i128::from(rate.den));
            let off = i128::from(rate.frames(length_ms)) * 1000 * den - i128::from(length_ms) * num;
            prop_assert!(-1000 * den < 2 * off && 2 * off <= 1000 * den);
            let off = i128::from(rate.sample_at(frame)) * num - i128::from(frame) * 48_000 * den;
            prop_assert!(-num < 2 * off && 2 * off <= num);
        }

        #[test]
        fn neighbouring_cuts_share_no_frame_and_lose_none(
            steps in prop::collection::vec(1i64..1500, 40..80), split_ms in 200u64..1800,
        ) {
            let mut pts = 0;
            let mut frames = Vec::new();
            for duration in steps.into_iter().cycle() {
                if pts > 38_400 { break; }
                frames.push(SourceFrame { pts, duration });
                pts += duration;
            }
            let part = |range| cut(frames.clone(), range).unwrap();
            let (all, left, right) = (part((0, 2000)), part((0, split_ms)), part((split_ms, 2000)));
            prop_assert_eq!(left.frames + right.frames, all.frames);
            prop_assert!((left.length_us + right.length_us).abs_diff(all.length_us) <= 1);
            prop_assert!(right.seek_us.abs_diff(left.length_us) <= 1);
        }
    }
}
