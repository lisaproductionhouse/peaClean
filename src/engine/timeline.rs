//! Cầu nối giữa các bộ đọc timeline (FCP7 XML, dự án `.drp`) và dữ kiện mà giao diện GPUI cần
//! (`ClipFacts`).
//!
//! Ở đây chỉ đọc và chuyển đổi dữ liệu. Cộng khoảng an toàn, gộp đoạn và bộ lọc là việc của
//! `plan.rs`, nên timeline được đọc với padding bằng 0.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::drp::{self, DrpTimeline};
use super::models::{Cut, Extracted};
use super::pathurl::pathurl_to_filesystem_path;
use super::xml_parser::{self, ParseOutcome};
use crate::backend::{ProjectTimeline, TimelineInspection};
use crate::paths;
use crate::state::{ClipFacts, LogLine, Tone};

const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
const NO_CLIPS: &str = "Timeline không có clip nào";

/// Đọc và kiểm tra một file timeline. Chạy ở luồng nền.
pub fn inspect(path: &Path) -> TimelineInspection {
    if path.is_dir() {
        return invalid("Đây là thư mục, hãy thả file timeline");
    }
    let extension = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "xml" | "fcpxml" => inspect_xml(path),
        "drp" => inspect_project(path),
        "" => invalid("File không có phần mở rộng"),
        other => invalid(format!("Định dạng .{other} không được hỗ trợ")),
    }
}

fn inspect_xml(path: &Path) -> TimelineInspection {
    match xml_parser::parse_timeline(path, 0.0, 0.0) {
        Ok(outcome) => {
            let (found, has_media) = from_xml(outcome);
            if found.cuts.is_empty() && !has_media {
                return invalid(NO_CLIPS);
            }
            to_inspection(&file_name(path), found)
        }
        Err(message) => invalid(short_reason(&message)),
    }
}

/// Mỗi timeline của dự án là một kết quả riêng; timeline rỗng vẫn được liệt kê (0 clip).
fn inspect_project(path: &Path) -> TimelineInspection {
    let timelines = match drp::read_project(path) {
        Ok(timelines) => timelines,
        Err(reason) => return invalid(reason),
    };
    let file = file_name(path);
    TimelineInspection::Project(
        timelines
            .into_iter()
            .map(|timeline| project_timeline(&file, timeline))
            .collect(),
    )
}

fn project_timeline(file: &str, timeline: DrpTimeline) -> ProjectTimeline {
    let label = format!("{file} · {}", timeline.name);
    let result = match timeline.content {
        // Có nội dung nhưng không đọc ra được gì: báo lỗi thay vì coi là timeline rỗng.
        Some(found)
            if timeline.unresolved > 0
                && found.cuts.is_empty()
                && found.referenced.is_empty() =>
        {
            invalid("Không đọc được clip nào trong timeline")
        }
        Some(found) => to_inspection(&label, found),
        None => invalid("Không đọc được nội dung timeline"),
    };
    ProjectTimeline {
        name: timeline.name,
        unresolved: timeline.unresolved,
        result,
    }
}

fn invalid(reason: impl Into<String>) -> TimelineInspection {
    TimelineInspection::Invalid {
        reason: reason.into(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Cột nguồn chỉ đủ chỗ cho một dòng ngắn, nên rút gọn thông báo lỗi của bộ đọc XML.
fn short_reason(message: &str) -> &'static str {
    if message.contains("FCPXML") {
        "Cần xuất dạng FCP7 XML"
    } else if message.starts_with("Không thể đọc file") {
        "Không đọc được file"
    } else if message.starts_with("Lỗi phân tích cú pháp") {
        "File XML bị lỗi cú pháp"
    } else if message.contains("track video") {
        "Timeline không có track video"
    } else {
        "Không phải timeline FCP7 XML"
    }
}

/// Kết quả của bộ đọc XML về cùng dạng với bộ đọc `.drp`. Giá trị thứ hai cho biết XML có khai
/// báo đường dẫn media nào không.
fn from_xml(outcome: ParseOutcome) -> (Extracted, bool) {
    // Mọi file được khai báo trong XML (kể cả audio, timeline lồng) được coi là đã dùng.
    let mut referenced = Vec::new();
    let mut has_media = false;
    for file in &outcome.referenced_files {
        if let Some(source) = file.pathurl.as_deref().and_then(pathurl_to_filesystem_path) {
            has_media = true;
            referenced.push(source);
        }
        if let Some(name) = &file.name {
            referenced.push(PathBuf::from(name));
        }
    }

    let cuts = outcome
        .clips
        .into_iter()
        .map(|interval| Cut {
            source: interval
                .source_path
                .as_deref()
                .and_then(pathurl_to_filesystem_path)
                .unwrap_or_else(|| PathBuf::from(&interval.file_name)),
            label: interval.file_name,
            start: interval.start,
            end: interval.end,
            file_secs: interval.file_duration_seconds,
        })
        .collect();

    let found = Extracted {
        cuts,
        referenced,
        warnings: outcome.warnings,
        time_remap: outcome.time_remap_files,
        rate_mismatch: outcome.rate_mismatch_files,
    };
    (found, has_media)
}

/// Gom các đoạn theo file gốc: mỗi file media một `ClipFacts`, giữ thứ tự xuất hiện.
fn to_inspection(label: &str, found: Extracted) -> TimelineInspection {
    let notes = notes(label, &found);
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut clips: Vec<ClipFacts> = Vec::new();
    for cut in found.cuts {
        let position = *index
            .entry(paths::normalize(&cut.source))
            .or_insert_with(|| {
                clips.push(new_clip(cut.source.clone(), &cut.label));
                clips.len() - 1
            });
        let clip = &mut clips[position];
        if clip.total_secs <= 0.0 {
            clip.total_secs = cut.file_secs.unwrap_or(0.0);
        }
        clip.segments.push((cut.start, cut.end));
    }
    for clip in &mut clips {
        clip.segments.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    TimelineInspection::Valid {
        clips,
        referenced: found.referenced,
        notes,
    }
}

fn new_clip(source: PathBuf, label: &str) -> ClipFacts {
    // Đường dẫn không tuyệt đối thì không tra đĩa (tránh khớp nhầm file trong thư mục đang chạy).
    let metadata = source
        .is_absolute()
        .then(|| std::fs::metadata(&source).ok())
        .flatten()
        .filter(|meta| meta.is_file());
    // Tên file thật (lấy từ đường dẫn) để LosslessCut mở đúng video.
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| label.to_string());

    ClipFacts {
        name,
        source_found: metadata.is_some(),
        size_mb: metadata.map_or(0.0, |meta| meta.len() as f64 / BYTES_PER_MB),
        total_secs: 0.0,
        segments: Vec::new(),
        source,
    }
}

/// Ghi chú của bộ đọc, hiện trong nhật ký khi chuyển đổi. `label` là tên file (kèm tên timeline
/// với `.drp`).
fn notes(label: &str, found: &Extracted) -> Vec<LogLine> {
    let mut notes: Vec<LogLine> = found
        .warnings
        .iter()
        .map(|warning| LogLine::new(Tone::Warning, format!("{label}: {warning}")))
        .collect();
    if !found.time_remap.is_empty() {
        notes.push(LogLine::new(
            Tone::Info,
            format!(
                "{label}: đã tính lại điểm cắt cho {} file dùng Time Remap: {}",
                found.time_remap.len(),
                found.time_remap.join(", ")
            ),
        ));
    }
    if !found.rate_mismatch.is_empty() {
        notes.push(LogLine::new(
            Tone::Info,
            format!(
                "{label}: {} file khác FPS dự án, đã quy đổi theo timeline: {}",
                found.rate_mismatch.len(),
                found.rate_mismatch.join(", ")
            ),
        ));
    }
    notes
}
