//! Media pool (`MediaPool/**/MpFolder.xml`): nơi giữ đường dẫn ĐÚNG của từng file media. Đường
//! dẫn ghi trên item của timeline có thể là đường dẫn cũ từ trước khi relink.

use std::collections::HashMap;
use std::path::PathBuf;

use roxmltree::Node;

use super::blob::{self, Field, Value};
use super::{child, child_text, native_path};

#[derive(Debug, Default)]
pub struct PoolItem {
    /// File media chính; `None` với generator, timeline...
    pub path: Option<PathBuf>,
    /// File khác mà item dùng (ví dụ audio đã đồng bộ).
    pub extra_paths: Vec<PathBuf>,
    /// Thời lượng file gốc (giây).
    pub total_secs: Option<f64>,
    /// Item là timeline hoặc compound clip: `DbId` của `Sm2Sequence` bên trong.
    pub sequence: Option<String>,
    pub is_generator: bool,
}

#[derive(Debug)]
pub struct TimelineRef {
    pub name: String,
    pub sequence: String,
    pub fps: Option<f64>,
    /// Thời điểm tạo (giây Unix).
    pub created: Option<i64>,
}

#[derive(Debug, Default)]
pub struct Pool {
    pub items: HashMap<String, PoolItem>,
    /// Các timeline của dự án.
    pub timelines: Vec<TimelineRef>,
}

impl Pool {
    /// Thêm một thư mục của media pool; `None` nếu XML không đọc được.
    pub fn add_folder(&mut self, xml: &str) -> Option<()> {
        let document = roxmltree::Document::parse(xml).ok()?;
        let items = document
            .descendants()
            .filter(|node| node.has_tag_name("MediaVec"))
            .flat_map(|list| list.children())
            .filter(|node| node.has_tag_name("Element"))
            .filter_map(|element| element.children().find(Node::is_element));

        for node in items {
            let Some(id) = node.attribute("DbId") else {
                continue;
            };
            let sequence = node
                .descendants()
                .find(|child| child.has_tag_name("Sm2Sequence"));
            if node.has_tag_name("Sm2MpTimelineClip") {
                // Timeline không có `Sm2Sequence` vẫn phải liệt kê, để báo lỗi thay vì bỏ sót.
                self.timelines.push(TimelineRef {
                    name: child_text(node, "Name").unwrap_or_default().to_string(),
                    sequence: sequence
                        .and_then(|found| found.attribute("DbId"))
                        .unwrap_or_default()
                        .to_string(),
                    fps: sequence
                        .and_then(|found| child_text(found, "FrameRate"))
                        .and_then(blob::hex_f64),
                    created: node
                        .descendants()
                        .find(|child| child.has_tag_name("Sm2Timeline"))
                        .and_then(|found| child_text(found, "CreateTimeInSecs"))
                        .and_then(|seconds| seconds.parse().ok()),
                });
            }

            // Phần video đứng trước, để đường dẫn chính là của video.
            let video = child(node, "Video")
                .into_iter()
                .flat_map(|v| v.descendants());
            let mut paths: Vec<PathBuf> = video
                .chain(node.descendants())
                .filter(|child| child.has_tag_name("Clip"))
                .filter_map(|clip| media_path(clip.text()?))
                .collect();
            let path = (!paths.is_empty()).then(|| paths.remove(0));
            paths.retain(|other| Some(other) != path.as_ref());

            self.items.insert(
                id.to_string(),
                PoolItem {
                    path,
                    extra_paths: paths,
                    total_secs: duration(node),
                    sequence: sequence
                        .and_then(|found| found.attribute("DbId"))
                        .map(str::to_string),
                    is_generator: node.has_tag_name("Sm2MpGenerator"),
                },
            );
        }
        Some(())
    }
}

/// Blob `Clip`: protobuf với trường 1 là thư mục, trường 2 là tên file.
fn media_path(text: &str) -> Option<PathBuf> {
    let data = blob::unpack_framed(&blob::hex(text)?)?;
    let (mut folder, mut name) = ("", "");
    for (number, value) in blob::fields(&data)? {
        match (number, value) {
            (1, Field::Bytes(bytes)) => folder = std::str::from_utf8(bytes).ok()?,
            (2, Field::Bytes(bytes)) => name = std::str::from_utf8(bytes).ok()?,
            _ => {}
        }
    }
    if name.is_empty() {
        return None;
    }
    let folder = folder.trim_end_matches(['/', '\\']);
    Some(if folder.is_empty() {
        native_path(name)
    } else {
        native_path(&format!("{folder}/{name}"))
    })
}

/// Thời lượng file video: `Video/BtVideoInfo/Time` là map Qt có `NumFrames` và `FrameRate`.
fn duration(item: Node) -> Option<f64> {
    let time = child(child(child(item, "Video")?, "BtVideoInfo")?, "Time")?;
    let map = blob::qt_map(&blob::hex(time.text()?)?)?;
    let frames = match map.get("NumFrames")? {
        Value::Int(frames) => *frames as f64,
        Value::Double(frames) => *frames,
        _ => return None,
    };
    let Value::Bytes(rate) = map.get("FrameRate")? else {
        return None;
    };
    let fps = blob::le_f64(rate).filter(|fps| *fps > 0.0)?;
    (frames > 0.0).then_some(frames / fps)
}
