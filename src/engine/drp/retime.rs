//! Đường cong đổi tốc độ của clip (`MediaTimemapBA`): trục ngang là thời gian trên trục đổi tốc
//! độ (giây), trục dọc là thời gian trên file nguồn (giây). Clip phát ngược có đường đi xuống.

use super::blob::{self, Field, Value};

#[derive(Debug, Clone, Copy, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    /// Tay nắm phía trước và phía sau keyframe (đường thẳng thì nằm trùng đoạn kề bên).
    pub handle_in: (f64, f64),
    pub handle_out: (f64, f64),
}

#[derive(Debug)]
pub enum Timemap {
    /// Không đổi tốc độ.
    Linear,
    /// Ít nhất hai keyframe, sắp theo `x`.
    Curve(Vec<Point>),
    /// Có đổi tốc độ nhưng không đọc được đường cong.
    Unknown,
}

pub fn parse(data: &[u8]) -> Timemap {
    match data.first() {
        // Kiểu 2: đường thẳng, không đổi tốc độ.
        None | Some(2) => Timemap::Linear,
        _ => points(data).map_or(Timemap::Unknown, Timemap::Curve),
    }
}

fn points(data: &[u8]) -> Option<Vec<Point>> {
    let map = blob::qt_map(data)?;
    let Value::Bytes(keyframes) = map.get("KeyframesBA")? else {
        return None;
    };
    let payload = blob::flagged(keyframes)?;

    let mut points = Vec::new();
    for (number, field) in blob::proto(&payload)? {
        let (1, Field::Bytes(message)) = (number, field) else {
            continue;
        };
        let mut point = Point::default();
        for (number, field) in blob::proto(message)? {
            match (number, field) {
                (1, Field::Fixed64(raw)) => point.x = f64::from_le_bytes(raw),
                (2, Field::Fixed64(raw)) => point.y = f64::from_le_bytes(raw),
                (3, Field::Bytes(raw)) => {
                    let at = |index: usize| {
                        raw.get(index * 8..)
                            .and_then(blob::f64_le)
                            .unwrap_or(0.0)
                    };
                    point.handle_in = (at(0), at(1));
                    point.handle_out = (at(2), at(3));
                }
                _ => {}
            }
        }
        points.push(point);
    }
    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    (points.len() >= 2).then_some(points)
}

/// Giá trị đường cong tại `x` (nội suy thẳng; ngoài hai đầu thì giữ giá trị đầu/cuối).
pub fn value_at(points: &[Point], x: f64) -> f64 {
    if x <= points[0].x {
        return points[0].y;
    }
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if x <= b.x {
            if b.x <= a.x {
                return b.y;
            }
            return a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x);
        }
    }
    points[points.len() - 1].y
}

/// Thời điểm thấp nhất và cao nhất trên file nguồn khi chạy từ `from` tới `to`.
pub fn range(points: &[Point], from: f64, to: f64) -> (f64, f64) {
    let (a, b) = (value_at(points, from), value_at(points, to));
    let mut low = a.min(b);
    let mut high = a.max(b);
    for point in points.iter().filter(|p| p.x > from && p.x < to) {
        low = low.min(point.y);
        high = high.max(point.y);
    }
    (low, high)
}

/// Đường cong có đoạn uốn (ease) không? Khi có thì nội suy thẳng chỉ là gần đúng.
pub fn is_smoothed(points: &[Point]) -> bool {
    points.windows(2).any(|pair| {
        let (a, b) = (&pair[0], &pair[1]);
        let segment = (b.x - a.x, b.y - a.y);
        let length = segment.0.hypot(segment.1);
        [a.handle_out, b.handle_in].into_iter().any(|handle| {
            let size = handle.0.hypot(handle.1);
            let cross = handle.0 * segment.1 - handle.1 * segment.0;
            size > 1e-9 && length > 1e-9 && cross.abs() > 0.01 * size * length
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64) -> Point {
        Point {
            x,
            y,
            ..Point::default()
        }
    }

    #[test]
    fn measures_the_source_range_of_a_speed_change() {
        let points = [point(0.0, 0.0), point(10.0, 40.0), point(20.0, 50.0)];
        assert_eq!(range(&points, 5.0, 15.0), (20.0, 45.0));
    }

    #[test]
    fn a_reversed_curve_still_gives_low_then_high() {
        let points = [point(0.0, 26.84), point(26.84, 0.0)];
        let (low, high) = range(&points, 8.09, 9.85);
        assert!((low - 16.99).abs() < 0.001 && (high - 18.75).abs() < 0.001);
    }

    #[test]
    fn includes_a_turning_point_inside_the_clip() {
        let points = [point(0.0, 0.0), point(2.0, 8.0), point(4.0, 2.0)];
        assert_eq!(range(&points, 1.0, 3.0), (4.0, 8.0));
    }

    #[test]
    fn flags_only_curves_whose_handles_bend() {
        let mut points = [point(0.0, 0.0), point(4.0, 2.0)];
        points[0].handle_out = (0.4, 0.2);
        points[1].handle_in = (-0.4, -0.2);
        assert!(!is_smoothed(&points));
        points[1].handle_in = (-0.4, 0.0);
        assert!(is_smoothed(&points));
    }

    #[test]
    fn type_two_means_no_speed_change() {
        assert!(matches!(parse(&[2, 0, 0]), Timemap::Linear));
        assert!(matches!(parse(&[0, 0, 0, 1, 9]), Timemap::Unknown));
    }
}
