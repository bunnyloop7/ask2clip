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
