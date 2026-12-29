//! Timeline (`SeqContainer/*.xml`): các track và item trên đó. Vị trí và độ dài tính bằng khung
//! hình của timeline.

use std::collections::HashMap;
use std::path::PathBuf;

use roxmltree::Node;

use super::{blob, child, child_text, native_path};

#[derive(Debug, Default)]
pub struct Item {
    pub is_transition: bool,
    pub name: String,
    pub start: Option<f64>,
    pub duration: Option<f64>,
    /// Khung hình đầu tiên được dùng, tính từ đầu file (trên trục của đường cong tốc độ).
    pub source_in: Option<f64>,
    pub media_ref: Option<String>,
    /// Đường dẫn ghi trên item, có thể đã cũ.
    pub file_path: Option<PathBuf>,
    pub media_fps: Option<f64>,
    /// `MediaTimemapBA`: cách item đổi tốc độ.
    pub time_map: String,
    /// Media nằm sâu hơn trong item (ví dụ take khác): chỉ để đánh dấu "đã dùng".
    pub other_refs: Vec<String>,
    pub other_paths: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct Track {
    pub is_video: bool,
    pub items: Vec<Item>,
}

/// Các track theo `DbId` của `Sm2Sequence`.
pub type Sequences = HashMap<String, Vec<Track>>;

/// Thêm các track của một file `SeqContainer`; `None` nếu XML không đọc được.
pub fn add_container(sequences: &mut Sequences, xml: &str) -> Option<()> {
    let document = roxmltree::Document::parse(xml).ok()?;
    for track in document
        .descendants()
        .filter(|node| node.has_tag_name("Sm2TiTrack"))
    {
        let Some(sequence) = child_text(track, "Sequence").filter(|id| !id.is_empty()) else {
            continue;
        };
        let items = child(track, "Items")
            .into_iter()
            .flat_map(|list| list.children())
            .filter(|node| node.has_tag_name("Element"))
            .filter_map(|element| element.children().find(Node::is_element))
            .map(item)
            .collect();
        sequences
            .entry(sequence.to_string())
            .or_default()
            .push(Track {
                is_video: track
                    .ancestors()
                    .any(|node| node.has_tag_name("VideoTrackVec")),
                items,
            });
    }
    Some(())
}

fn item(node: Node) -> Item {
    let value = |name| child_text(node, name).filter(|text| !text.is_empty());
    let frames = |name| child_text(node, name).and_then(blob::frames);
    let deeper = |name: &'static str| {
        node.descendants()
            .filter(move |found| found.has_tag_name(name) && found.parent() != Some(node))
            .filter_map(|found| found.text().map(str::trim))
            .filter(|text| !text.is_empty())
    };

    Item {
        is_transition: node.has_tag_name("Sm2TiTransition"),
        name: value("Name").unwrap_or_default().to_string(),
        start: frames("Start"),
        duration: frames("Duration"),
        // Không ghi `In` nghĩa là dùng từ đầu file.
        source_in: match child_text(node, "In") {
            Some(text) => blob::frames(text),
            None => Some(0.0),
        },
        media_ref: value("MediaRef").map(str::to_string),
        file_path: value("MediaFilePath").map(native_path),
        media_fps: value("MediaFrameRate").and_then(blob::hex_f64),
        time_map: value("MediaTimemapBA").unwrap_or_default().to_string(),
        other_refs: deeper("MediaRef").map(str::to_string).collect(),
        other_paths: deeper("MediaFilePath").map(native_path).collect(),
    }
}
