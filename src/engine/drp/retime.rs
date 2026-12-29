//! Đổi tốc độ (`MediaTimemapBA`): ánh xạ giây trên đường cong (trục mà `In` và `Duration` tính
//! theo) sang giây trên file gốc.

use super::blob::{self, Field, Value};

/// Một điểm `(x, y)`: x là giây trên đường cong, y là giây trên file gốc.
type Point = (f64, f64);

#[derive(Clone, Copy, Debug, Default)]
pub struct Key {
    pub at: Point,
    /// Tay cầm Bézier, tính tương đối so với `at`.
    pub handle_in: Point,
    pub handle_out: Point,
}

#[derive(Debug)]
pub enum TimeMap {
    /// Không đổi tốc độ; kèm độ dài file theo đường cong (nếu có) để kiểm tra chéo.
    Identity {
        length: Option<f64>,
    },
    Curve(Vec<Key>),
}

/// `None` nếu là dạng chưa gặp.
pub fn decode(hex: &str) -> Option<TimeMap> {
    if hex.trim().is_empty() {
        return Some(TimeMap::Identity { length: None });
    }
    let data = blob::hex(hex)?;
    match data.first()? {
        // Dạng gọn của item không đổi tốc độ.
        2 => Some(TimeMap::Identity {
            length: data
                .get(1..9)
                .and_then(|bytes| bytes.try_into().ok())
                .map(f64::from_be_bytes),
        }),
        0 => curve(&data),
        _ => None,
    }
}

/// Map Qt có `KeyframesBA`: protobuf, mỗi trường 1 là một keyframe.
fn curve(data: &[u8]) -> Option<TimeMap> {
    let map = blob::qt_map(data)?;
    let Value::Bytes(packed) = map.get("KeyframesBA")? else {
        return None;
    };
    let unpacked = blob::unpack(packed)?;
    let keys = blob::fields(&unpacked)?
        .into_iter()
        .map(|field| match field {
            (1, Field::Bytes(message)) => key(message),
            _ => None,
        })
        .collect::<Option<Vec<Key>>>()?;
    let ordered = keys.windows(2).all(|pair| pair[0].at.0 < pair[1].at.0);
    (keys.len() >= 2 && ordered).then_some(TimeMap::Curve(keys))
}

/// Trường 1 là x, trường 2 là y (bỏ trống nghĩa là 0), trường 3 là tay cầm: 6 số thực, bốn số
/// đầu là (vào x, vào y, ra x, ra y).
fn key(message: &[u8]) -> Option<Key> {
    let mut key = Key::default();
    for (number, value) in blob::fields(message)? {
        match (number, value) {
            (1, Field::Fixed64(bytes)) => key.at.0 = f64::from_le_bytes(bytes),
            (2, Field::Fixed64(bytes)) => key.at.1 = f64::from_le_bytes(bytes),
            (3, Field::Bytes(bytes)) => {
                let number = |index: usize| blob::le_f64(bytes.get(index * 8..)?);
                key.handle_in = (number(0)?, number(1)?);
                key.handle_out = (number(2)?, number(3)?);
            }
            _ => {}
        }
    }
    (key.at.0.is_finite() && key.at.1.is_finite()).then_some(key)
}

impl TimeMap {
    /// Khoảng giây trên file gốc mà đoạn `[from, to]` của đường cong đi qua. Phát ngược, đứng
    /// khung hay đi tới rồi lùi đều cho đúng khoảng nhỏ nhất tới lớn nhất.
    pub fn source_range(&self, from: f64, to: f64) -> Point {
        match self {
            TimeMap::Identity { .. } => (from, to),
            TimeMap::Curve(keys) => curve_range(keys, from, to),
        }
    }
}

fn curve_range(keys: &[Key], from: f64, to: f64) -> Point {
    let (first, last) = (keys[0].at.0, keys[keys.len() - 1].at.0);
    let (from, to) = (from.clamp(first, last), to.clamp(first, last));
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);

    for pair in keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let (start, end) = (from.max(a.at.0), to.min(b.at.0));
        if start > end {
            continue;
        }
        let xs = [
            a.at.0,
            a.at.0 + a.handle_out.0,
            b.at.0 + b.handle_in.0,
            b.at.0,
        ];
        let ys = [
            a.at.1,
            a.at.1 + a.handle_out.1,
            b.at.1 + b.handle_in.1,
            b.at.1,
        ];
        let (t0, t1) = (solve(xs, start), solve(xs, end));
        let inside = turning_points(ys)
            .into_iter()
            .flatten()
            .filter(|t| *t > t0 && *t < t1);
        for t in [t0, t1].into_iter().chain(inside) {
            let y = bezier(ys, t);
            low = low.min(y);
            high = high.max(y);
        }
    }
    (low, high)
}

fn bezier(p: [f64; 4], t: f64) -> f64 {
    let u = 1.0 - t;
    u * u * u * p[0] + 3.0 * u * u * t * p[1] + 3.0 * u * t * t * p[2] + t * t * t * p[3]
}

/// Tham số `t` mà tại đó x(t) = `x`; x(t) tăng dần nên chia đôi là đủ.
fn solve(xs: [f64; 4], x: f64) -> f64 {
    if x <= xs[0] {
        return 0.0;
    }
    if x >= xs[3] {
        return 1.0;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..60 {
        let middle = (low + high) / 2.0;
        if bezier(xs, middle) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// Các `t` mà đạo hàm của y bằng 0 (đường cong quay đầu).
fn turning_points(p: [f64; 4]) -> [Option<f64>; 2] {
    let (d0, d1, d2) = (p[1] - p[0], p[2] - p[1], p[3] - p[2]);
    let (a, b, c) = (d0 - 2.0 * d1 + d2, 2.0 * (d1 - d0), d0);
    if a.abs() < 1e-12 {
        return [(b.abs() > 1e-12).then(|| -c / b), None];
    }
    let discriminant = b * b - 4.0 * a * c;
    if discriminant < 0.0 {
        return [None, None];
    }
    let root = discriminant.sqrt();
    [Some((-b - root) / (2.0 * a)), Some((-b + root) / (2.0 * a))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[Point]) -> TimeMap {
        TimeMap::Curve(
            points
                .iter()
                .map(|&at| Key {
                    at,
                    ..Key::default()
                })
                .collect(),
        )
    }

    fn close(actual: Point, expected: Point) {
        assert!(
            (actual.0 - expected.0).abs() < 1e-6 && (actual.1 - expected.1).abs() < 1e-6,
            "{actual:?} != {expected:?}"
        );
    }

    #[test]
    fn speed_ramps_follow_each_segment() {
        // 100% trong 4 s đầu, sau đó 400%.
        let map = line(&[(0.0, 0.0), (4.0, 4.0), (6.0, 12.0)]);
        close(map.source_range(1.0, 3.0), (1.0, 3.0));
        close(map.source_range(3.0, 5.0), (3.0, 8.0));
        // Đuôi transition vượt quá đường cong thì dừng ở hết file.
        close(map.source_range(5.0, 9.0), (8.0, 12.0));
    }

    #[test]
    fn reverse_and_freeze_report_the_footage_shown() {
        let reverse = line(&[(0.0, 26.84), (26.84, 0.0)]);
        close(reverse.source_range(8.0, 10.0), (16.84, 18.84));
        // Tới 5 s, đứng khung, rồi lùi về 2 s.
        let bounce = line(&[(0.0, 0.0), (5.0, 5.0), (8.0, 5.0), (11.0, 2.0)]);
        close(bounce.source_range(6.0, 7.0), (5.0, 5.0));
        close(bounce.source_range(4.0, 10.0), (3.0, 5.0));
    }

    #[test]
    fn eased_curves_include_the_overshoot() {
        // Tay cầm đẩy y vọt quá điểm cuối rồi quay lại.
        let map = TimeMap::Curve(vec![
            Key {
                at: (0.0, 0.0),
                handle_out: (1.0, 6.0),
                ..Key::default()
            },
            Key {
                at: (3.0, 3.0),
                handle_in: (-1.0, 3.0),
                ..Key::default()
            },
        ]);
        let (low, high) = map.source_range(0.0, 3.0);
        assert!(low.abs() < 1e-6, "{low}");
        assert!(high > 4.0 && high < 6.0, "{high}");
    }
}
