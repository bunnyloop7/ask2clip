//! Picture sizes (docs/02 §3.2, §6.2). Integers only, so every platform gets the same pixels.

const MIN_EDGE: u128 = 144;
const MAX_EDGE: u128 = 3840;

/// Width to height.
pub type Ratio = (u64, u64);

/// Width and height for an aspect ratio and a short edge, both even. Sizes above 3840 shrink to
/// fit. `None` if the short edge would fall below 144.
pub fn output_size(ratio: Ratio, short_edge: u32) -> Option<(u32, u32)> {
    let is_tall = ratio.0 < ratio.1;
    let min = u128::from(ratio.0.min(ratio.1));
    let max = u128::from(ratio.0.max(ratio.1));
    if min == 0 {
        return None;
    }
    let nearest_even = |edge: u128, num: u128, den: u128| 2 * ((edge * num + den) / (2 * den));

    let mut short = u128::from(short_edge);
    let mut long = nearest_even(short, max, min);
    if long > MAX_EDGE {
        long = MAX_EDGE;
        short = nearest_even(MAX_EDGE, min, max);
    }
    if short < MIN_EDGE {
        return None;
    }
    let (short, long) = (u32::try_from(short).ok()?, u32::try_from(long).ok()?);
    Some(if is_tall {
        (short, long)
    } else {
        (long, short)
    })
}

/// The shape in which a video is shown: stored pixels, stretched by the pixel ratio, then turned by
/// `rotation` degrees in either direction. An unknown pixel ratio (`0` on either side) counts as
/// square. `None` if there is no picture.
pub fn display_ratio(
    (width, height): (u32, u32),
    (pixel_width, pixel_height): (u32, u32),
    rotation: i32,
) -> Option<Ratio> {
    let (pixel_width, pixel_height) = match (pixel_width, pixel_height) {
        (0, _) | (_, 0) => (1, 1),
        ratio => ratio,
    };
    let width = u64::from(width) * u64::from(pixel_width);
    let height = u64::from(height) * u64::from(pixel_height);
    let divisor = gcd(width, height);
    if width == 0 || height == 0 {
        return None;
    }
    let (width, height) = (width / divisor, height / divisor);
    Some(if rotation.rem_euclid(180) == 90 {
        (height, width)
    } else {
        (width, height)
    })
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A picture scaled to an even size and centred on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub width: u32,
    pub height: u32,
    /// Distance between the edges of the picture and the canvas: the border for [`contain`], the
    /// part to crop for [`cover`].
    pub x: u32,
    pub y: u32,
}

/// Fits the whole picture on an even canvas. Rounds down, so it never sticks out.
pub fn contain(ratio: Ratio, canvas: (u32, u32)) -> Option<Placement> {
    let even = |num: u128, den: u128| (num / den / 2 * 2).max(2);
    place(ratio, canvas, true, even)
}

/// Fills an even canvas with the picture. Rounds up, so it never leaves a gap.
pub fn cover(ratio: Ratio, canvas: (u32, u32)) -> Option<Placement> {
    let even = |num: u128, den: u128| num.div_ceil(den).next_multiple_of(2);
    place(ratio, canvas, false, even)
}

fn place(
    ratio: Ratio,
    canvas: (u32, u32),
    inside: bool,
    even: impl Fn(u128, u128) -> u128,
) -> Option<Placement> {
    let (ratio_w, ratio_h) = (u128::from(ratio.0), u128::from(ratio.1));
    if ratio_w == 0 || ratio_h == 0 {
        return None;
    }
    let (canvas_w, canvas_h) = (u128::from(canvas.0), u128::from(canvas.1));
    let is_wider = ratio_w * canvas_h >= canvas_w * ratio_h;
    let (width, height) = if is_wider == inside {
        (
            canvas.0,
            u32::try_from(even(canvas_w * ratio_h, ratio_w)).ok()?,
        )
    } else {
        (
            u32::try_from(even(canvas_h * ratio_w, ratio_h)).ok()?,
            canvas.1,
        )
    };
    Some(Placement {
        width,
        height,
        x: width.abs_diff(canvas.0) / 2,
        y: height.abs_diff(canvas.1) / 2,
    })
}

/// The part of a stored picture that a crop keeps. All numbers are even.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropArea {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
}

/// The largest part with the shape `ratio`. `position` goes from 0 (left or top) to 1000. The
/// pixel ratio is that of [`display_ratio`]. `None` if the picture has that shape already.
pub fn crop_area(
    (width, height): (u32, u32),
    (pixel_width, pixel_height): (u32, u32),
    ratio: Ratio,
    position: u16,
) -> Option<CropArea> {
    let (pixel_width, pixel_height) = match (pixel_width, pixel_height) {
        (0, _) | (_, 0) => (1, 1),
        ratio => ratio,
    };
    let across = u128::from(ratio.0) * u128::from(pixel_height);
    let down = u128::from(ratio.1) * u128::from(pixel_width);
    let (full_width, full_height) = (u128::from(width), u128::from(height));
    if across == 0 || down == 0 {
        return None;
    }
    let nearest_even =
        |num: u128, den: u128, most: u32| (2 * ((num + den) / (2 * den))).min(most.into()) / 2 * 2;
    let is_wider = full_width * down > full_height * across;
    let (kept_width, kept_height) = if is_wider {
        (
            nearest_even(full_height * across, down, width),
            full_height / 2 * 2,
        )
    } else {
        (
            full_width / 2 * 2,
            nearest_even(full_width * down, across, height),
        )
    };
    let kept = (
        u32::try_from(kept_width).ok()?,
        u32::try_from(kept_height).ok()?,
    );
    if kept.0 == 0 || kept.1 == 0 || kept == (width / 2 * 2, height / 2 * 2) {
        return None;
    }
    let offset = |room: u32| {
        let place = (room * u32::from(position.min(1000)) + 1000) / 2000 * 2;
        place.min(room / 2 * 2)
    };
    Some(CropArea {
        width: kept.0,
        height: kept.1,
        x: offset(width - kept.0),
        y: offset(height - kept.1),
    })
}

/// Blur strength for the background, 2 % of the short edge of the canvas.
pub fn blur_radius((width, height): (u32, u32)) -> u32 {
    ((width.min(height) + 25) / 50).clamp(2, 24)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn crop_areas() {
        let area = |size, pixel, ratio, position| {
            crop_area(size, pixel, ratio, position).map(|a| (a.width, a.height, a.x, a.y))
        };
        let hd = (1920, 1080);
        assert_eq!(area(hd, (1, 1), (9, 16), 0), Some((608, 1080, 0, 0)));
        assert_eq!(area(hd, (1, 1), (9, 16), 500), Some((608, 1080, 656, 0)));
        assert_eq!(area(hd, (1, 1), (9, 16), 1000), Some((608, 1080, 1312, 0)));
        assert_eq!(area(hd, (1, 1), (9, 16), 9999), Some((608, 1080, 1312, 0)));
        assert_eq!(
            area((1080, 1920), (1, 1), (1, 1), 250),
            Some((1080, 1080, 0, 210))
        );
        assert_eq!(area((1080, 1920), (1, 1), (9, 16), 0), None);
        let odd = area((1889, 144), (1, 1), (9, 16), 1000);
        assert_eq!(odd, Some((82, 144, 1806, 0)));
        // 720 stored pixels are shown as 768.
        assert_eq!(
            area((720, 576), (16, 15), (1, 1), 0),
            Some((540, 576, 0, 0))
        );
    }

    proptest! {
        #[test]
        fn a_crop_stays_inside_and_keeps_its_shape(
            width in 144_u32..4000,
            height in 144_u32..4000,
            ratio in prop::sample::select(vec![(9, 16), (1, 1), (4, 5), (16, 9)]),
            position in 0_u16..=1000,
        ) {
            if let Some(area) = crop_area((width, height), (1, 1), ratio, position) {
                prop_assert!(area.x + area.width <= width && area.y + area.height <= height);
                prop_assert!([area.width, area.height, area.x, area.y].iter().all(|n| n % 2 == 0));
                let shown = f64::from(area.width) / f64::from(area.height);
                let wanted = ratio.0 as f64 / ratio.1 as f64;
                prop_assert!((shown / wanted - 1.0).abs() < 0.03, "{shown} {wanted}");
            }
        }
    }

    #[test]
    fn display_ratios() {
        for (size, pixel, rotation, expected) in [
            ((1920, 1080), (1, 1), 0, Some((16, 9))),
            ((1920, 1080), (1, 1), -90, Some((9, 16))),
            ((1920, 1080), (1, 1), 270, Some((9, 16))),
            ((1920, 1080), (1, 1), -180, Some((16, 9))),
            ((720, 576), (16, 15), 0, Some((4, 3))),
            ((720, 576), (16, 15), 90, Some((3, 4))),
            ((853, 481), (1, 1), 180, Some((853, 481))),
            ((853, 481), (4, 3), -270, Some((1443, 3412))),
            ((1280, 720), (0, 1), 0, Some((16, 9))),
            ((0, 720), (1, 1), 0, None),
        ] {
            assert_eq!(
                display_ratio(size, pixel, rotation),
                expected,
                "{size:?} {pixel:?}"
            );
        }
    }

    #[test]
    fn placements() {
        let at = |width, height, x, y| {
            Some(Placement {
                width,
                height,
                x,
                y,
            })
        };
        let tall = (1080, 1920);
        assert_eq!(contain((16, 9), tall), at(1080, 606, 0, 657));
        assert_eq!(cover((16, 9), tall), at(3414, 1920, 1167, 0));
        assert_eq!(contain((9, 16), tall), at(1080, 1920, 0, 0));
        assert_eq!(cover((9, 16), tall), at(1080, 1920, 0, 0));
        assert_eq!(contain((9, 16), (1920, 1080)), at(606, 1080, 657, 0));
        assert_eq!(cover((9, 16), (1920, 1080)), at(1920, 3414, 0, 1167));
        assert_eq!(contain((10_000, 1), tall), at(1080, 2, 0, 959));
        assert_eq!(contain((0, 1), tall), None);
        assert_eq!(cover((u64::MAX, 1), tall), None);
    }

    #[test]
    fn blur_radii() {
        for (canvas, radius) in [
            ((144, 144), 3),
            ((854, 480), 10),
            ((1080, 1920), 22),
            ((3840, 2160), 24),
        ] {
            assert_eq!(blur_radius(canvas), radius, "{canvas:?}");
        }
    }

    proptest! {
        #[test]
        fn pictures_fit_and_keep_their_shape(
            width in 16u32..8192, height in 16u32..8192,
            pixel in (1u32..100, 1u32..100), quarter_turns in -4i32..=4,
            canvas in (72u32..=1920, 72u32..=1920),
        ) {
            let canvas = (canvas.0 * 2, canvas.1 * 2);
            let ratio = display_ratio((width, height), pixel, quarter_turns * 90).unwrap();
            let off = |p: Placement| {
                let (w, h) = (f64::from(p.width), f64::from(p.height));
                let exact = ratio.0 as f64 / ratio.1 as f64;
                if p.width == canvas.0 { h - w / exact } else { w - h * exact }
            };

            let inside = contain(ratio, canvas).unwrap();
            prop_assert!(inside.width <= canvas.0 && inside.height <= canvas.1);
            prop_assert!(inside.width == canvas.0 || inside.height == canvas.1);
            prop_assert!((-2.0..=2.0).contains(&off(inside)));

            let outside = cover(ratio, canvas).unwrap();
            prop_assert!(outside.width >= canvas.0 && outside.height >= canvas.1);
            prop_assert!(outside.width == canvas.0 || outside.height == canvas.1);
            prop_assert!((-2.0..=2.0).contains(&off(outside)));

            for p in [inside, outside] {
                prop_assert!(p.width % 2 == 0 && p.height % 2 == 0);
                prop_assert_eq!(p.width.abs_diff(canvas.0), p.x * 2);
                prop_assert_eq!(p.height.abs_diff(canvas.1), p.y * 2);
            }
        }
    }
}
