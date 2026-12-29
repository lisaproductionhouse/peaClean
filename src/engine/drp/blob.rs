//! Giải mã các khối dữ liệu mà Resolve ghi dạng hex trong XML: QVariantMap của Qt, protobuf,
//! nén zstd/zlib. Dữ liệu không đúng dạng thì trả `None`, không panic.

use std::collections::HashMap;
use std::io::Read;

/// Chặn khối nén "bung" quá lớn.
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;
/// Độ sâu tối đa của map/list lồng nhau.
const MAX_DEPTH: usize = 16;

pub fn hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().as_bytes();
    if text.len() & 1 == 1 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16);
    text.chunks_exact(2)
        .map(|pair| Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8))
        .collect()
}

/// Số thực 64-bit little-endian ở 8 byte đầu (`FrameRate`, phần lẻ của số khung hình...).
pub fn f64_le(bytes: &[u8]) -> Option<f64> {
    Some(f64::from_le_bytes(bytes.get(..8)?.try_into().ok()?))
}

/// Số khung hình dạng `N` hoặc `N|<phần lẻ: f64 hex>` (các thẻ `Start`, `Duration`, `In`).
pub fn frames(text: &str) -> Option<f64> {
    let text = text.trim();
    let (whole, fraction) = text.split_once('|').unwrap_or((text, ""));
    let whole: f64 = if whole.is_empty() {
        0.0
    } else {
        whole.parse().ok()?
    };
    let fraction = if fraction.is_empty() {
        0.0
    } else {
        f64_le(&hex(fraction)?)?
    };
    Some(whole + fraction).filter(|value| value.is_finite())
}

// ---------------------------------------------------------------------------
// QVariantMap (QDataStream, big-endian)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    /// Map lồng bên trong: chỉ đọc để đi qua, chưa cần nội dung.
    Other,
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Int(value) => Some(*value as f64),
            Value::Float(value) => Some(*value),
            _ => None,
        }
    }
}

/// Khối `[u32 = 1][số mục][khóa QString, QVariant]...`.
pub fn qt_map(data: &[u8]) -> Option<HashMap<String, Value>> {
    let mut reader = Reader(data);
    if reader.u32()? != 1 {
        return None;
    }
    reader.map(0)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        if count > self.0.len() {
            return None;
        }
        let (head, rest) = self.0.split_at(count);
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    /// QString: độ dài tính bằng byte rồi UTF-16BE; `0xFFFFFFFF` là chuỗi rỗng kiểu null.
    fn text(&mut self) -> Option<String> {
        let length = self.u32()?;
        if length == u32::MAX {
            return Some(String::new());
        }
        let units: Vec<u16> = self
            .take(length as usize)?
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    /// Số phần tử của map/list; không thể nhiều hơn số byte còn lại.
    fn count(&mut self) -> Option<usize> {
        let count = self.u32()? as usize;
        (count <= self.0.len()).then_some(count)
    }

    fn map(&mut self, depth: usize) -> Option<HashMap<String, Value>> {
        let mut map = HashMap::new();
        for _ in 0..self.count()? {
            let key = self.text()?;
            let value = self.value(depth + 1)?;
            map.insert(key, value);
        }
        Some(map)
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let kind = self.u32()?;
        self.u8()?; // cờ "null"
        Some(match kind {
            1 => Value::Int(i64::from(self.u8()?)),
            2 => Value::Int(i64::from(self.u32()? as i32)),
            3 => Value::Int(i64::from(self.u32()?)),
            4 | 5 => Value::Int(self.u64()? as i64),
            6 => Value::Float(f64::from_bits(self.u64()?)),
            8 => {
                self.map(depth)?;
                Value::Other
            }
            9 => {
                let mut list = Vec::new();
                for _ in 0..self.count()? {
                    list.push(self.value(depth + 1)?);
                }
                Value::List(list)
            }
            10 => Value::Text(self.text()?),
            11 => {
                let mut list = Vec::new();
                for _ in 0..self.count()? {
                    list.push(Value::Text(self.text()?));
                }
                Value::List(list)
            }
            12 => {
                let length = self.u32()?;
                if length == u32::MAX {
                    Value::Bytes(Vec::new())
                } else {
                    Value::Bytes(self.take(length as usize)?.to_vec())
                }
            }
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------------------
// protobuf
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub enum Field<'a> {
    Varint,
    Fixed64([u8; 8]),
    Bytes(&'a [u8]),
    Fixed32,
}

fn varint(reader: &mut Reader<'_>) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = reader.u8()?;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// Một tầng protobuf: (số trường, giá trị).
pub fn proto(data: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut reader = Reader(data);
    let mut fields = Vec::new();
    while !reader.0.is_empty() {
        let key = varint(&mut reader)?;
        let field = match key & 7 {
            0 => {
                varint(&mut reader)?;
                Field::Varint
            }
            1 => Field::Fixed64(reader.take(8)?.try_into().ok()?),
            2 => {
                let length = varint(&mut reader)?;
                Field::Bytes(reader.take(usize::try_from(length).ok()?)?)
            }
            5 => {
                reader.take(4)?;
                Field::Fixed32
            }
            _ => return None,
        };
        fields.push((key >> 3, field));
    }
    Some(fields)
}

// ---------------------------------------------------------------------------
// Khối nén
// ---------------------------------------------------------------------------

/// `[cờ][dữ liệu]`: cờ `0x81` là nén zstd, `0x80` là không nén.
pub fn flagged(data: &[u8]) -> Option<Vec<u8>> {
    match data.split_first()? {
        (0x81, body) => {
            let decoder = ruzstd::decoding::StreamingDecoder::new(body).ok()?;
            read_limited(decoder)
        }
        (0x80, body) => Some(body.to_vec()),
        _ => None,
    }
}

/// Khối thông tin media: `[u32 = 2][u32 độ dài][cờ][dữ liệu]`.
pub fn framed(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = Reader(data);
    if reader.u32()? != 2 {
        return None;
    }
    let length = reader.u32()? as usize;
    if length != reader.0.len() {
        return None;
    }
    flagged(reader.0)
}

/// `[u32 độ dài sau khi giải nén][luồng zlib]` (`CompositionBA`).
pub fn unzlib(data: &[u8]) -> Option<Vec<u8>> {
    read_limited(flate2::read::ZlibDecoder::new(data.get(4..)?))
}

fn read_limited(reader: impl Read) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    reader.take(MAX_UNPACKED).read_to_end(&mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_whole_and_fractional_frame_counts() {
        assert_eq!(frames("57"), Some(57.0));
        assert_eq!(frames(""), Some(0.0));
        // 0,25 dạng f64 little-endian.
        assert_eq!(frames("359|000000000000d03f"), Some(359.25));
        assert_eq!(frames("abc"), None);
    }

    #[test]
    fn reads_a_qt_map() {
        // {"n": int 5, "s": bytes [1, 2]}
        let data = hex(concat!(
            "00000001",
            "00000002",
            "00000002006e",
            "000000020000000005",
            "000000020073",
            "0000000c00000000020102",
        ))
        .unwrap();
        let map = qt_map(&data).unwrap();
        assert_eq!(map["n"].number(), Some(5.0));
        assert_eq!(map["s"], Value::Bytes(vec![1, 2]));
    }

    #[test]
    fn rejects_truncated_blobs_without_panicking() {
        assert!(qt_map(&[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff]).is_none());
        assert!(proto(&[0x0a, 0x7f, 1]).is_none());
        assert!(framed(&[0, 0, 0, 2, 0, 0, 0, 9, 0x80]).is_none());
        assert!(flagged(&[]).is_none());
        assert!(hex("abc").is_none());
    }
}
