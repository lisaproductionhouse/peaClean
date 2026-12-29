//! Giải mã các dạng dữ liệu mà Resolve nhét vào XML của `.drp` (dịch ngược, không có tài liệu):
//!
//! - chuỗi hex; số thực little-endian ghi dạng hex (`FrameRate`, phần lẻ của `In`);
//! - `QVariantMap` theo định dạng `QDataStream` của Qt (big-endian, chuỗi UTF-16);
//! - protobuf, có thể nén zstd: byte đầu `0x81` là nén, `0x80` là để nguyên.
//!
//! Mọi hàm trả `None` khi gặp thứ không hiểu được, để nơi gọi chọn cách xử lý an toàn.

use std::collections::HashMap;
use std::io::Read as _;

/// Giới hạn sau giải nén của một blob, phòng file hỏng làm phình bộ nhớ.
const MAX_UNPACKED: u64 = 16 * 1024 * 1024;
/// Độ sâu tối đa của map lồng nhau.
const MAX_DEPTH: u8 = 8;

pub fn hex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.trim().as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let digit = |byte: u8| (byte as char).to_digit(16);
    pairs
        .iter()
        .map(|&[high, low]| Some((digit(high)? * 16 + digit(low)?) as u8))
        .collect()
}

/// Số thực đầu tiên (8 byte little-endian) của một khối byte.
pub fn le_f64(bytes: &[u8]) -> Option<f64> {
    let head = bytes.get(..8)?.try_into().ok()?;
    Some(f64::from_le_bytes(head)).filter(|value| value.is_finite())
}

/// Số thực ghi dạng hex, ví dụ `0000000000003940…` = 25.0.
pub fn hex_f64(text: &str) -> Option<f64> {
    le_f64(&hex(text.trim().get(..16)?)?)
}

/// Vị trí hoặc độ dài tính bằng khung hình của timeline: `"359"`, hoặc `"359|00f4…"` (phần
/// nguyên và phần lẻ). Rỗng nghĩa là 0.
pub fn frames(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    match text.split_once('|') {
        Some((whole, fraction)) => Some(whole.parse::<i64>().ok()? as f64 + hex_f64(fraction)?),
        None => Some(text.parse::<i64>().ok()? as f64),
    }
}

// ---------------------------------------------------------------------------
// QVariantMap
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Double(f64),
    Text(String),
    Bytes(Vec<u8>),
    /// Kiểu không cần dùng tới nội dung (map lồng, danh sách).
    Other,
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(count)?;
        self.0 = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    /// Khối byte có độ dài đứng trước; `0xFFFFFFFF` là rỗng.
    fn block(&mut self) -> Option<&'a [u8]> {
        match self.u32()? {
            u32::MAX => Some(&[]),
            length => self.take(length as usize),
        }
    }

    fn string(&mut self) -> Option<String> {
        let (pairs, _) = self.block()?.as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_be_bytes(pair)).collect();
        String::from_utf16(&units).ok()
    }

    fn variant(&mut self, depth: u8) -> Option<Value> {
        let kind = self.u32()?;
        self.take(1)?; // cờ null
        Some(match kind {
            1 => Value::Int(i64::from(self.array::<1>()?[0])),
            2 => Value::Int(i64::from(i32::from_be_bytes(self.array()?))),
            3 => Value::Int(i64::from(self.u32()?)),
            4 | 5 => Value::Int(i64::from_be_bytes(self.array()?)),
            6 => Value::Double(f64::from_be_bytes(self.array()?)),
            8 => {
                self.map(depth + 1)?;
                Value::Other
            }
            9 => {
                for _ in 0..self.u32()? {
                    self.variant(depth.checked_add(1).filter(|d| *d <= MAX_DEPTH)?)?;
                }
                Value::Other
            }
            10 => Value::Text(self.string()?),
            12 => Value::Bytes(self.block()?.to_vec()),
            _ => return None,
        })
    }

    fn map(&mut self, depth: u8) -> Option<HashMap<String, Value>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut map = HashMap::new();
        for _ in 0..self.u32()? {
            let key = self.string()?;
            map.insert(key, self.variant(depth)?);
        }
        Some(map)
    }
}

/// `00000001` (phiên bản) rồi một `QVariantMap`.
pub fn qt_map(data: &[u8]) -> Option<HashMap<String, Value>> {
    let mut reader = Reader(data);
    if reader.u32()? != 1 {
        return None;
    }
    reader.map(0)
}

// ---------------------------------------------------------------------------
// Protobuf (không có schema) và zstd
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field<'a> {
    Varint(u64),
    Fixed64([u8; 8]),
    Bytes(&'a [u8]),
    Fixed32,
}

fn varint(reader: &mut Reader<'_>) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = reader.array::<1>()?[0];
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// Các trường của một thông điệp protobuf, theo thứ tự xuất hiện.
pub fn fields(data: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut reader = Reader(data);
    let mut fields = Vec::new();
    while !reader.0.is_empty() {
        let key = varint(&mut reader)?;
        let value = match key & 7 {
            0 => Field::Varint(varint(&mut reader)?),
            1 => Field::Fixed64(reader.array()?),
            2 => {
                let length = usize::try_from(varint(&mut reader)?).ok()?;
                Field::Bytes(reader.take(length)?)
            }
            5 => {
                reader.take(4)?;
                Field::Fixed32
            }
            _ => return None,
        };
        fields.push((key >> 3, value));
    }
    Some(fields)
}

/// Bỏ byte cờ và giải nén nếu cần.
pub fn unpack(data: &[u8]) -> Option<Vec<u8>> {
    let (&flag, mut body) = data.split_first()?;
    match flag {
        0x80 => Some(body.to_vec()),
        0x81 => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(&mut body).ok()?;
            let mut unpacked = Vec::new();
            decoder
                .take(MAX_UNPACKED + 1)
                .read_to_end(&mut unpacked)
                .ok()?;
            (unpacked.len() as u64 <= MAX_UNPACKED).then_some(unpacked)
        }
        _ => None,
    }
}

/// Khối có tiêu đề: `00000002`, độ dài (u32 big-endian), rồi phần đưa cho [`unpack`].
pub fn unpack_framed(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = Reader(data);
    if reader.u32()? != 2 {
        return None;
    }
    unpack(reader.block()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_positions_keep_their_fraction() {
        assert_eq!(frames("90000"), Some(90000.0));
        assert_eq!(frames(""), Some(0.0));
        assert_eq!(frames("55|000000000000e03f"), Some(55.5));
        assert_eq!(frames("55|zz"), None);
        assert_eq!(hex_f64("00000000000039400000000000000000"), Some(25.0));
    }

    #[test]
    fn zstd_blob_from_a_real_project_unpacks_to_protobuf() {
        // Keyframe của một clip đổi tốc độ, chép nguyên từ file `.drp` mẫu (chỉ chứa số).
        let blob = hex(concat!(
            "8128b52ffd60060015030094040a321a30000a4409291daebb9d411d4011f483933c6e",
            "563140143905bedd152040113499aaacf51032dcc2d9a0219fbf6000d69eee15d63f40",
            "cb8617ebb49b4540111f85eb51b89e4a0900b906944200040b1200f9ac9001c1a2249c",
            "8c086801"
        ))
        .unwrap();
        let unpacked = unpack(&blob).unwrap();
        let keyframes = fields(&unpacked).unwrap();
        assert_eq!(keyframes.len(), 4);
        assert!(keyframes
            .iter()
            .all(|(number, value)| *number == 1 && matches!(value, Field::Bytes(_))));
        // Khung bị cụt thì báo lỗi chứ không trả dữ liệu dở.
        assert_eq!(unpack(&blob[..blob.len() / 2]), None);
    }

    #[test]
    fn plain_protobuf_and_bad_input() {
        assert_eq!(unpack(&[0x80, 0x08, 0x01]), Some(vec![0x08, 0x01]));
        assert_eq!(fields(&[0x08, 0x01]), Some(vec![(1, Field::Varint(1))]));
        assert_eq!(fields(&[0x0a, 0x05, 0x00]), None);
    }
}
