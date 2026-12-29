#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

const CURSOR_OFFSET: i32 = 16;

pub fn place_popup(cursor: Point, popup: Size, work_area: Rect) -> Point {
    let area_w = i64::from(work_area.width);
    let area_h = i64::from(work_area.height);
    let pop_w = i64::from(popup.width);
    let pop_h = i64::from(popup.height);
    let min_x = i64::from(work_area.x);
    let min_y = i64::from(work_area.y);

    let desired_x = i64::from(cursor.x) - pop_w / 2;
    let desired_y = i64::from(cursor.y) + i64::from(CURSOR_OFFSET);

    let x = if pop_w >= area_w {
        min_x
    } else {
        desired_x.clamp(min_x, min_x + area_w - pop_w)
    };
    let y = if pop_h >= area_h {
        min_y
    } else {
        desired_y.clamp(min_y, min_y + area_h - pop_h)
    };

    Point {
        x: x.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        y: y.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
    }
}

/// A screen in the units window positions are given in, with how many of them one logical pixel
/// takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub work_area: Rect,
    pub scale: f64,
}

/// Where a remembered window goes. `size` and `min` are logical inner sizes, `frame` is what the
/// title bar and the borders add in screen units, and `screens` starts with the primary one.
/// Returns the position and the inner size in screen units, and the screen they are on.
pub fn fit_window(
    position: Option<Point>,
    size: Size,
    min: Size,
    frame: Size,
    screens: &[Screen],
) -> Option<(Option<Point>, Size, Screen)> {
    let shared = |screen: &Screen| {
        position.map_or(0, |position| {
            let inner = scale_logical_size(size, screen.scale);
            let area = screen.work_area;
            let along = |start: i32, length: u32, from: i32, span: u32| {
                let end =
                    (i64::from(start) + i64::from(length)).min(i64::from(from) + i64::from(span));
                (end - i64::from(start.max(from))).max(0)
            };
            along(position.x, inner.width + frame.width, area.x, area.width)
                * along(position.y, inner.height + frame.height, area.y, area.height)
        })
    };
    // The earlier screen wins a tie, so a window that is on none goes to the primary one.
    let screen = *screens.iter().rev().max_by_key(|screen| shared(screen))?;
    let area = screen.work_area;
    let wanted = scale_logical_size(size, screen.scale);
    let smallest = scale_logical_size(min, screen.scale);
    // A screen smaller than the minimum cannot hold the window anyway.
    let fitted = Size {
        width: wanted
            .width
            .min(area.width.saturating_sub(frame.width))
            .max(smallest.width),
        height: wanted
            .height
            .min(area.height.saturating_sub(frame.height))
            .max(smallest.height),
    };
    let inside = |at: i32, outer: u32, from: i32, span: u32| {
        let last = i64::from(from) + (i64::from(span) - i64::from(outer)).max(0);
        i64::from(at)
            .clamp(i64::from(from), last)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    let placed = position.map(|position| Point {
        x: inside(position.x, fitted.width + frame.width, area.x, area.width),
        y: inside(
            position.y,
            fitted.height + frame.height,
            area.y,
            area.height,
        ),
    });
    Some((placed, fitted, screen))
}

pub fn scale_logical_size(size: Size, scale_factor: f64) -> Size {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    Size {
        width: ((f64::from(size.width) * scale).round().max(1.0)) as u32,
        height: ((f64::from(size.height) * scale).round().max(1.0)) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_within_primary_monitor_work_area() {
        let work = Rect {
            x: 0,
            y: 25,
            width: 1920,
            height: 1015,
        };
        let popup = Size {
            width: 560,
            height: 460,
        };

        assert_eq!(
            place_popup(Point { x: 10, y: 30 }, popup, work),
            Point { x: 0, y: 46 }
        );
        assert_eq!(
            place_popup(Point { x: 1910, y: 1030 }, popup, work),
            Point { x: 1360, y: 580 }
        );
    }

    #[test]
    fn supports_negative_coordinates_and_mixed_dpi_monitors() {
        let left_work = Rect {
            x: -2560,
            y: -400,
            width: 2560,
            height: 1400,
        };
        let popup = scale_logical_size(
            Size {
                width: 560,
                height: 460,
            },
            1.5,
        );
        assert_eq!(
            popup,
            Size {
                width: 840,
                height: 690
            }
        );

        let top_left = place_popup(Point { x: -2550, y: -395 }, popup, left_work);
        assert_eq!(top_left, Point { x: -2560, y: -379 });

        let bottom_right = place_popup(Point { x: -20, y: 980 }, popup, left_work);
        assert_eq!(bottom_right, Point { x: -840, y: 310 });
    }

    const MIN: Size = Size {
        width: 800,
        height: 560,
    };
    const FRAME: Size = Size {
        width: 16,
        height: 39,
    };
    const PRIMARY: Screen = Screen {
        work_area: Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        },
        scale: 1.0,
    };
    const LEFT_150: Screen = Screen {
        work_area: Rect {
            x: -2880,
            y: -200,
            width: 2880,
            height: 1560,
        },
        scale: 1.5,
    };

    fn fit(x: i32, y: i32, width: u32, height: u32) -> (Point, Size) {
        let (position, size, _) = fit_window(
            Some(Point { x, y }),
            Size { width, height },
            MIN,
            FRAME,
            &[PRIMARY, LEFT_150],
        )
        .unwrap();
        (position.unwrap(), size)
    }

    #[test]
    fn a_window_that_fits_stays_where_it_was() {
        assert_eq!(
            fit(100, 80, 1000, 700),
            (
                Point { x: 100, y: 80 },
                Size {
                    width: 1000,
                    height: 700
                }
            )
        );
    }

    #[test]
    fn a_logical_size_keeps_its_physical_size_on_a_150_percent_screen() {
        let physical = Size {
            width: 1680,
            height: 1140,
        };
        assert_eq!(
            fit(-2000, 0, 1120, 760),
            (Point { x: -2000, y: 0 }, physical)
        );
        // What is read back from the window is what was saved, so it does not grow.
        assert_eq!(
            (
                (f64::from(physical.width) / 1.5).round() as u32,
                (f64::from(physical.height) / 1.5).round() as u32,
            ),
            (1120, 760)
        );
    }

    #[test]
    fn the_title_bar_is_brought_back_into_reach() {
        // Above the screen.
        assert_eq!(fit(300, -500, 1000, 700).0, Point { x: 300, y: 0 });
        // Mostly off the right and the bottom edge.
        assert_eq!(fit(1800, 1000, 1000, 700).0, Point { x: 904, y: 301 });
        // On a monitor that is gone.
        assert_eq!(fit(5000, 3000, 1000, 700).0, Point { x: 904, y: 301 });
    }

    #[test]
    fn a_window_is_neither_larger_than_the_screen_nor_smaller_than_its_minimum() {
        assert_eq!(
            fit(50, 50, 4000, 3000),
            (
                Point { x: 0, y: 0 },
                Size {
                    width: 1904,
                    height: 1001
                }
            )
        );
        assert_eq!(fit(50, 50, 300, 200).1, MIN);
    }

    #[test]
    fn a_window_without_a_position_is_fitted_to_the_primary_screen() {
        let size = Size {
            width: 3000,
            height: 600,
        };
        let (position, fitted, screen) =
            fit_window(None, size, MIN, FRAME, &[PRIMARY, LEFT_150]).unwrap();
        assert_eq!(position, None);
        assert_eq!(
            fitted,
            Size {
                width: 1904,
                height: 600
            }
        );
        assert_eq!(screen, PRIMARY);
        assert_eq!(fit_window(None, size, MIN, FRAME, &[]), None);
    }

    #[test]
    fn pins_oversized_popup_to_work_area_origin() {
        let small = Rect {
            x: -800,
            y: 40,
            width: 400,
            height: 300,
        };
        let popup = Size {
            width: 560,
            height: 460,
        };
        assert_eq!(
            place_popup(Point { x: -600, y: 200 }, popup, small),
            Point { x: -800, y: 40 }
        );
    }
}
