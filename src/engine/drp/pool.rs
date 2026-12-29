//! Media pool của dự án (`MediaPool/**/MpFolder.xml`): file media, thời lượng, và danh sách
//! timeline.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use super::blob::{self, Value};
use super::child_text;

/// Một mục trong media pool: file video/audio, timeline, compound, generator...
#[derive(Default)]
pub struct Item {
    pub path: Option<String>,
    pub duration_secs: Option<f64>,
    pub fps: Option<f64>,
    /// Sequence nằm bên trong mục (timeline lồng, compound, multicam).
    pub sequences: Vec<String>,
    /// `CompositionBA` (hex) của composition Fusion nằm trong mục.
    pub compositions: Vec<String>,
    pub generator: bool,
}

pub struct Timeline {
    pub sequence: String,
    pub name: String,
    pub fps: Option<f64>,
}

#[derive(Default)]
pub struct Pool {
    items: HashMap<String, Item>,
    /// `UniqueMediaPoolItemId` -> `DbId`.
    aliases: HashMap<String, String>,
    pub timelines: Vec<Timeline>,
}

impl Pool {
    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items
            .get(id)
            .or_else(|| self.items.get(self.aliases.get(id)?))
    }

    pub fn read(&mut self, document: &Document<'_>) {
        for node in document.descendants().filter(Node::is_element) {
            let tag = node.tag_name().name();
            if tag == "Sm2Timeline" {
                self.add_timeline(node);
            } else if tag.starts_with("Sm2Mp") && tag != "Sm2MpFolder" {
                self.add_item(node);
            }
        }
    }

    fn add_timeline(&mut self, node: Node<'_, '_>) {
        let Some(sequence) = node
            .children()
            .find(|c| c.has_tag_name("Sequence"))
            .and_then(|c| c.children().find(|c| c.has_tag_name("Sm2Sequence")))
        else {
            return;
        };
        let Some(id) = sequence.attribute("DbId") else {
            return;
        };
        if self.timelines.iter().any(|t| t.sequence == id) {
            return;
        }
        self.timelines.push(Timeline {
            sequence: id.to_string(),
            name: child_text(node, "Name")
                .unwrap_or("Timeline không tên")
                .to_string(),
            fps: child_text(sequence, "FrameRate")
                .and_then(|text| blob::f64_le(&blob::hex(text)?))
                .filter(|fps| *fps > 0.0),
        });
    }

    fn add_item(&mut self, node: Node<'_, '_>) {
        let Some(id) = node.attribute("DbId") else {
            return;
        };
        let mut item = Item {
            generator: node.has_tag_name("Sm2MpGenerator"),
            ..Item::default()
        };
        // Video và ảnh ghi ở `BtVideoInfo`; file chỉ có tiếng ở `BtAudioInfo`.
        let find = |tag| node.descendants().find(|n| n.has_tag_name(tag));
        if let Some(info) = find("BtVideoInfo").or_else(|| find("BtAudioInfo")) {
            item.path = child_text(info, "Clip").and_then(clip_path);
            if let Some(time) =
                child_text(info, "Time").and_then(|text| blob::qt_map(&blob::hex(text)?))
            {
                item.fps = match time.get("FrameRate") {
                    Some(Value::Bytes(raw)) => blob::f64_le(raw).filter(|fps| *fps > 0.0),
                    _ => None,
                };
                item.duration_secs = time
                    .get("NumFrames")
                    .and_then(Value::number)
                    .zip(item.fps)
                    .map(|(frames, fps)| frames / fps)
                    .filter(|secs| *secs > 0.0);
            }
        }
        for child in node.descendants().filter(Node::is_element) {
            if child.has_tag_name("Sm2Sequence") {
                item.sequences
                    .extend(child.attribute("DbId").map(str::to_string));
            } else if child.has_tag_name("CompositionBA") {
                let text = child.text().map(str::trim).filter(|t| !t.is_empty());
                item.compositions.extend(text.map(str::to_string));
            }
        }
        if let Some(alias) = child_text(node, "UniqueMediaPoolItemId") {
            self.aliases.insert(alias.to_string(), id.to_string());
        }
        self.items.insert(id.to_string(), item);
    }
}

/// Đường dẫn file từ khối `Clip`: protobuf với trường 1 là thư mục, trường 2 là tên file.
fn clip_path(text: &str) -> Option<String> {
    let payload = blob::framed(&blob::hex(text)?)?;
    let mut folder = None;
    let mut name = None;
    for (number, field) in blob::proto(&payload)? {
        if let blob::Field::Bytes(raw) = field {
            match number {
                1 => folder = std::str::from_utf8(raw).ok(),
                2 => name = std::str::from_utf8(raw).ok(),
                _ => {}
            }
        }
    }
    let (folder, name) = (folder?, name?);
    if folder.is_empty() || name.is_empty() {
        return None;
    }
    let separator = if folder.contains('\\') { '\\' } else { '/' };
    Some(format!(
        "{}{separator}{name}",
        folder.trim_end_matches(separator)
    ))
}
