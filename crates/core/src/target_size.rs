//! How a precise cut stays below a file size. The numbers are bits per second.

use crate::dto::TargetSize;
use crate::engine::ffmpeg::{Budget, Source};
use crate::geometry::output_size;
use crate::time::PreciseCut;

const SMALLER_EDGES: [u32; 4] = [1080, 720, 480, 360];
/// With fewer bits per pixel libx264 shows blocks, and a smaller picture looks better.
const MIN_BITS_PER_PIXEL: f64 = 0.035;
/// With more bits per pixel nothing gets visibly better.
const MAX_BITS_PER_PIXEL: f64 = 0.15;
const MIN_VIDEO_BPS: u64 = 60_000;
/// The share of the file that is planned. libx264 does not hit a size exactly.
const PLANNED: f64 = 0.98;

/// The index of an MP4 file: every picture and every AAC packet takes some bytes.
const HEADER_BYTES: f64 = 4096.0;
const BYTES_PER_FRAME: f64 = 16.0;
const AUDIO_INDEX_BYTES_PER_SECOND: f64 = 470.0;

pub fn budget(target: TargetSize, source: &Source, cut: &PreciseCut) -> Budget {
    let (frames, length_us) = source.output_length(cut);
    let length = (length_us as f64 / 1e6).max(0.001);
    let rate = frames as f64 / length;
    let mut index = HEADER_BYTES + frames as f64 * BYTES_PER_FRAME;
    if source.has_audio {
        index += length * AUDIO_INDEX_BYTES_PER_SECOND;
    }
    let total = (target.bytes() as f64 * PLANNED - index).max(0.0) * 8.0 / length;
    let audio_bps = match total {
        _ if !source.has_audio => 0,
        ..500_000.0 => 64_000,
        ..1_000_000.0 => 96_000,
        _ => 128_000,
    };
    let video = total - audio_bps as f64;

    let pixels_per_second =
        |(width, height): (u32, u32)| f64::from(width) * f64::from(height) * rate;
    let whole = output_size(source.shape, source.short_edge / 2 * 2);
    let is_enough = |size| video >= pixels_per_second(size) * MIN_BITS_PER_PIXEL;
    let size = if whole.is_none_or(is_enough) {
        None
    } else {
        let smaller: Vec<_> = SMALLER_EDGES
            .into_iter()
            .filter(|&edge| edge < source.short_edge)
            .filter_map(|edge| output_size(source.shape, edge))
            .collect();
        let fitting = smaller.iter().copied().find(|&size| is_enough(size));
        fitting.or(smaller.last().copied())
    };
    let most = size.or(whole).map_or(f64::MAX, |size| {
        pixels_per_second(size) * MAX_BITS_PER_PIXEL
    });
    Budget {
        video_bps: (video.min(most) as u64).max(MIN_VIDEO_BPS),
        audio_bps,
        size,
    }
}

/// For another try after a file of `bytes` was too large.
pub fn reduced(budget: Budget, target: TargetSize, bytes: u64) -> Budget {
    let share = target.bytes() as f64 / bytes.max(1) as f64 * 0.95;
    Budget {
        video_bps: (budget.video_bps as f64 * share.min(0.95)) as u64,
        ..budget
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::engine::ffmpeg::Color;
    use crate::time::{Fade, Retime, Speed};

    fn plan(target: TargetSize, seconds: u64, short_edge: u32) -> Budget {
        plan_at(target, seconds, short_edge, Speed::NORMAL)
    }

    fn plan_at(target: TargetSize, seconds: u64, short_edge: u32, speed: Speed) -> Budget {
        let source = Source {
            file: Path::new("source.mp4"),
            shape: (16, 9),
            short_edge,
            color: Color::Tagged,
            has_audio: true,
            is_mono: false,
            crop: None,
            retime: Retime::new(speed, (30, 1)),
            fade: Fade::NONE,
        };
        let cut = PreciseCut {
            seek_us: 0,
            frames: seconds * 30,
            length_us: seconds * 1_000_000,
            held: None,
        };
        budget(target, &source, &cut)
    }

    #[test]
    fn the_bits_are_planned_for_the_length_of_the_output() {
        let half = Speed::new(50).unwrap();
        let double = Speed::new(200).unwrap();
        for target in [TargetSize::Mb10, TargetSize::Mb50] {
            assert_eq!(
                plan_at(target, 30, 1080, half),
                plan(target, 60, 1080),
                "{target:?}"
            );
            assert_eq!(
                plan_at(target, 120, 1080, double),
                plan(target, 60, 1080),
                "{target:?}"
            );
        }
    }

    #[test]
    fn long_clips_get_a_smaller_picture() {
        assert_eq!(plan(TargetSize::Mb10, 20, 1080).size, None);
        assert_eq!(plan(TargetSize::Mb10, 60, 1080).size, Some((1280, 720)));
        assert_eq!(plan(TargetSize::Mb50, 60, 1080).size, None);
        assert_eq!(plan(TargetSize::Mb10, 360, 1080).size, Some((640, 360)));
        assert_eq!(plan(TargetSize::Mb10, 360, 240).size, None);
    }

    #[test]
    fn stays_below_the_target_even_for_the_longest_clip() {
        for target in [TargetSize::Mb10, TargetSize::Mb25, TargetSize::Mb50] {
            for seconds in [1, 10, 60, target.max_length_ms() / 1000] {
                let plan = plan(target, seconds, 2160);
                let bytes = (plan.video_bps + plan.audio_bps) * seconds / 8;
                assert!(bytes < target.bytes(), "{target:?} {seconds} s: {bytes}");
                assert!(plan.video_bps > MIN_VIDEO_BPS, "{target:?} {seconds} s");
            }
        }
    }

    #[test]
    fn short_clips_do_not_fill_the_target() {
        let plan = plan(TargetSize::Mb50, 2, 1080);
        assert!(plan.video_bps < 10_000_000, "{plan:?}");
        assert_eq!(plan.audio_bps, 128_000);
    }

    #[test]
    fn another_try_gets_fewer_bits() {
        let first = plan(TargetSize::Mb10, 60, 1080);
        let second = reduced(first, TargetSize::Mb10, 11_000_000);
        assert!(second.video_bps * 10 < first.video_bps * 9);
        assert_eq!(second.size, first.size);
    }
}
