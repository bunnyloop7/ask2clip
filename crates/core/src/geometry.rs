//! Output sizes (docs/02 §3.2). Integers only, so every platform gets the same pixels.

const MIN_EDGE: u64 = 144;
const MAX_EDGE: u64 = 3840;

/// Width and height for an aspect ratio and a short edge, both even. Sizes above 3840 shrink to
/// fit. `None` if the short edge would fall below 144.
pub fn output_size((ratio_w, ratio_h): (u32, u32), short_edge: u32) -> Option<(u32, u32)> {
    let min = u64::from(ratio_w.min(ratio_h));
    let max = u64::from(ratio_w.max(ratio_h));
    if min == 0 {
        return None;
    }
    let nearest_even = |edge: u64, num: u64, den: u64| 2 * ((edge * num + den) / (2 * den));

    let mut short = u64::from(short_edge);
    let mut long = nearest_even(short, max, min);
    if long > MAX_EDGE {
        long = MAX_EDGE;
        short = nearest_even(MAX_EDGE, min, max);
    }
    if short < MIN_EDGE {
        return None;
    }
    let (short, long) = (u32::try_from(short).ok()?, u32::try_from(long).ok()?);
    Some(if ratio_w < ratio_h {
        (short, long)
    } else {
        (long, short)
    })
}

#[cfg(test)]
mod tests {
    use super::output_size;

    #[test]
    fn output_sizes() {
        for (ratio, short_edge, expected) in [
            ((16, 9), 480, Some((854, 480))),
            ((16, 9), 2160, Some((3840, 2160))),
            ((9, 16), 1080, Some((1080, 1920))),
            ((1, 1), 720, Some((720, 720))),
            ((4, 5), 1080, Some((1080, 1350))),
            ((21, 9), 2160, Some((3840, 1646))),
            ((1080, 1920), 480, Some((480, 854))),
            ((100, 1), 2160, None),
            ((0, 9), 480, None),
        ] {
            assert_eq!(
                output_size(ratio, short_edge),
                expected,
                "{ratio:?} {short_edge}"
            );
        }
    }
}
