//! Where on the host's desktop a point of the shared picture is.
//!
//! The viewer sends fractions (0..1) of the picture, so its window size, zoom and DPI
//! do not matter. The shared monitor's rectangle (physical pixels; Tez Connect is
//! per-monitor DPI aware) turns them into a desktop pixel, and the virtual screen (all
//! monitors together) turns that into `SendInput`'s absolute 0..65535 range.

/// A rectangle in physical desktop pixels. `x`/`y` may be negative: monitors left of or
/// above the primary one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// The desktop pixel at fractions (`fx`, `fy`) of `monitor`.
pub fn to_desktop(monitor: &Rect, fx: f64, fy: f64) -> (i32, i32) {
    let along = |start: i32, size: u32, f: f64| {
        let last = size.saturating_sub(1) as f64;
        start + (f.clamp(0.0, 1.0) * last).round() as i32
    };
    (along(monitor.x, monitor.width, fx), along(monitor.y, monitor.height, fy))
}

/// `SendInput` absolute coordinates (`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`)
/// of a desktop pixel: 0 is the virtual screen's first pixel, 65535 its last.
pub fn to_absolute(point: (i32, i32), screen: &Rect) -> (i32, i32) {
    let along = |p: i32, start: i32, size: u32| {
        let last = i64::from(size.max(2) - 1);
        let offset = (i64::from(p) - i64::from(start)).clamp(0, last);
        ((offset * 65535 + last / 2) / last) as i32
    };
    (along(point.0, screen.x, screen.width), along(point.1, screen.y, screen.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIMARY: Rect = Rect { x: 0, y: 0, width: 2560, height: 1440 };

    #[test]
    fn fractions_cover_the_monitor_edge_to_edge() {
        assert_eq!(to_desktop(&PRIMARY, 0.0, 0.0), (0, 0));
        assert_eq!(to_desktop(&PRIMARY, 1.0, 1.0), (2559, 1439));
        assert_eq!(to_desktop(&PRIMARY, 0.5, 0.5), (1280, 720));
    }

    #[test]
    fn a_monitor_left_of_the_primary_has_negative_pixels() {
        let left = Rect { x: -1920, y: 200, width: 1920, height: 1080 };
        assert_eq!(to_desktop(&left, 0.0, 0.0), (-1920, 200));
        assert_eq!(to_desktop(&left, 1.0, 1.0), (-1, 1279));
    }

    #[test]
    fn absolute_coordinates_span_the_virtual_screen() {
        // Two monitors: 1920x1080 on the left, the 2560x1440 primary on the right.
        let screen = Rect { x: -1920, y: 0, width: 4480, height: 1440 };
        assert_eq!(to_absolute((-1920, 0), &screen), (0, 0));
        assert_eq!(to_absolute((2559, 1439), &screen), (65535, 65535));
        // The primary's first pixel lies 1920/4479 of the way across.
        let (x, _) = to_absolute((0, 0), &screen);
        assert_eq!(x, ((1920i64 * 65535 + 4479 / 2) / 4479) as i32);
        // Outside the screen is pinned to its edge.
        assert_eq!(to_absolute((99_999, -5), &screen), (65535, 0));
    }

    #[test]
    fn a_round_trip_lands_on_the_same_pixel() {
        // Windows maps absolute back with pixel = abs * (size - 1) / 65535 (rounded).
        let screen = Rect { x: -1920, y: 0, width: 4480, height: 1440 };
        for px in [-1920, -1, 0, 1, 1234, 2559] {
            let (abs, _) = to_absolute((px, 0), &screen);
            let back = (i64::from(abs) * 4479 + 65535 / 2) / 65535 - 1920;
            assert_eq!(back, i64::from(px), "pixel {px}");
        }
    }
}
