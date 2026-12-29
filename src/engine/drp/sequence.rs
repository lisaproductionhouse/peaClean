//! Nội dung từng timeline (`SeqContainer/*.xml`): track, clip và chuyển cảnh.

use std::collections::HashMap;

use roxmltree::{Document, Node};

use super::{blob, child_text};

pub struct Clip {
    pub name: String,
    /// Vị trí và độ dài trên timeline (khung hình timeline).
    pub start: f64,
    pub duration: f64,
    /// Điểm vào trên trục của file (khung hình timeline).
    pub source_in: f64,
    pub path: Option<String>,
    pub media_ref: Option<String>,
    /// `MediaTimemapBA` đã giải hex.
    pub timemap: Vec<u8>,
}

#[derive(Default)]
pub struct Track {
    pub video: bool,
    /// Sắp theo thời gian.
    pub clips: Vec<Clip>,
    /// Khoảng (khung hình timeline) của các chuyển cảnh trên track.
    pub transitions: Vec<(f64, f64)>,
    /// Mọi `MediaFilePath`, `MediaRef`, `CompositionBA` ở bất kỳ đâu trong track.
    pub paths: Vec<String>,
    pub refs: Vec<String>,
    pub compositions: Vec<String>,
    /// Số mục không đọc được vị trí trên timeline.
    pub broken: u32,
}

/// Mã sequence -> các track của nó.
pub type Sequences = HashMap<String, Vec<Track>>;

pub fn read(document: &Document<'_>, sequences: &mut Sequences) {
    walk(document.root_element(), false, sequences);
}

fn walk(node: Node<'_, '_>, video: bool, sequences: &mut Sequences) {
    if node.has_tag_name("Sm2TiTrack") {
        if let Some(id) = child_text(node, "Sequence") {
            sequences
                .entry(id.to_string())
                .or_default()
                .push(track(node, video));
        }
        return;
    }
    let video = video || node.has_tag_name("VideoTrackVec");
    for child in node.children().filter(Node::is_element) {
        walk(child, video, sequences);
    }
}

fn track(node: Node<'_, '_>, video: bool) -> Track {
    let mut track = Track {
        video,
        ..Track::default()
    };
    if let Some(items) = node.children().find(|c| c.has_tag_name("Items")) {
        for element in items.children().filter(Node::is_element) {
            // Mỗi `<Element>` bọc đúng một mục: clip hoặc chuyển cảnh.
            let Some(item) = element.children().find(Node::is_element) else {
                continue;
            };
            let number = |tag| child_text(item, tag).and_then(blob::frames);
            let (Some(start), Some(duration)) = (number("Start"), number("Duration")) else {
                track.broken += 1;
                continue;
            };
            if item.tag_name().name().contains("Transition") {
                track.transitions.push((start, start + duration));
                continue;
            }
            let Some(source_in) = child_text(item, "In").map_or(Some(0.0), blob::frames) else {
                track.broken += 1;
                continue;
            };
            track.clips.push(Clip {
                name: child_text(item, "Name").unwrap_or_default().to_string(),
                start,
                duration,
                source_in,
                path: child_text(item, "MediaFilePath").map(str::to_string),
                media_ref: child_text(item, "MediaRef").map(str::to_string),
                timemap: child_text(item, "MediaTimemapBA")
                    .and_then(blob::hex)
                    .unwrap_or_default(),
            });
        }
    }
    track.clips.sort_by(|a, b| a.start.total_cmp(&b.start));

    for child in node.descendants().filter(Node::is_element) {
        let list = match child.tag_name().name() {
            "MediaFilePath" => &mut track.paths,
            "MediaRef" => &mut track.refs,
            "CompositionBA" => &mut track.compositions,
            _ => continue,
        };
        if let Some(text) = child.text().map(str::trim).filter(|t| !t.is_empty()) {
            list.push(text.to_string());
        }
    }
    track
}
