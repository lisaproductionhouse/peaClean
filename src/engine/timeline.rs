//! Cầu nối giữa các bộ đọc timeline (FCP7 XML của bản egui, dự án `.drp`) và dữ kiện mà giao diện
//! GPUI cần (`SequenceFacts`, `ClipFacts`).
//!
//! Ở đây chỉ đọc và chuyển đổi dữ liệu. Cộng khoảng an toàn, gộp đoạn và bộ lọc là việc của
//! `plan.rs`, nên XML được đọc với padding bằng 0.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::drp;
use super::models::SourceRange;
use super::pathurl::pathurl_to_filesystem_path;
use super::project::{self, ProjectKind, CAPCUT_CONTENT, CAPCUT_META};
use super::xml_parser::{self, ParseOutcome};
use crate::backend::TimelineInspection;
use crate::paths;
use crate::state::{ClipFacts, LogLine, ProjectPart, SequenceFacts, Tone};

pub(crate) const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

/// Đọc và kiểm tra một file timeline. Chạy ở luồng nền.
pub fn inspect(path: &Path) -> TimelineInspection {
    let kind = ProjectKind::of(path);
    if kind == ProjectKind::CapCut {
        return recognize_capcut(path);
    }
    if path.is_dir() {
        return invalid("Là thư mục, không phải file");
    }

    match kind {
        ProjectKind::Xml => match xml_parser::parse_timeline(path, 0.0, 0.0) {
            Ok(outcome) => from_xml(path, outcome),
            Err(message) => invalid(short_reason(&message)),
        },
        ProjectKind::Resolve => match drp::read(path) {
            Ok(timelines) => from_drp(path, timelines),
            Err(reason) => invalid(reason),
        },
        ProjectKind::Premiere => {
            if path.is_file() {
                TimelineInspection::Recognized { parts: Vec::new() }
            } else {
                invalid("Không đọc được file")
            }
        }
        _ => match project::extension(path).as_str() {
            "" => invalid("File không có phần mở rộng"),
            "json" => invalid("Không phải file dự án CapCut (cần draft_content.json)"),
            other => invalid(format!("Định dạng .{other} không được hỗ trợ")),
        },
    }
}

/// Dự án CapCut (`path` là `draft_content.json`): kiểm tra cả hai file trong thư mục dự án.
fn recognize_capcut(path: &Path) -> TimelineInspection {
    let parts: Vec<ProjectPart> = [CAPCUT_CONTENT, CAPCUT_META]
        .into_iter()
        .map(|name| ProjectPart {
            name,
            found: path.with_file_name(name).is_file(),
        })
        .collect();
    TimelineInspection::Recognized { parts }
}

fn invalid(reason: impl Into<String>) -> TimelineInspection {
    TimelineInspection::Invalid {
        reason: reason.into(),
    }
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

fn from_xml(path: &Path, outcome: ParseOutcome) -> TimelineInspection {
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

    let clips = group_clips(outcome.clips.into_iter().map(|interval| {
        SourceRange {
            source: interval
                .source_path
                .as_deref()
                .and_then(pathurl_to_filesystem_path)
                .unwrap_or_else(|| PathBuf::from(&interval.file_name)),
            start: interval.start,
            end: interval.end,
            total_secs: interval.file_duration_seconds,
        }
    }));

    if clips.is_empty() && !has_media {
        return invalid("Timeline không có clip nào");
    }

    TimelineInspection::Valid {
        sequences: vec![SequenceFacts {
            name: file_label(path),
            included: true,
            clips,
            referenced,
            notes: notes(
                &file_label(path),
                &outcome.warnings,
                &outcome.time_remap_files,
                &outcome.rate_mismatch_files,
            ),
        }],
    }
}

/// Dự án `.drp`: mỗi timeline một `SequenceFacts`, mặc định chỉ tính timeline mới nhất.
fn from_drp(path: &Path, timelines: Vec<drp::Timeline>) -> TimelineInspection {
    let file = file_label(path);
    let several = timelines.len() > 1;
    let chosen = drp::default_timeline(&timelines);
    let sequences: Vec<SequenceFacts> = timelines
        .into_iter()
        .enumerate()
        .map(|(position, timeline)| {
            let label = if several {
                format!("{file} › {}", timeline.name)
            } else {
                file.clone()
            };
            SequenceFacts {
                notes: notes(
                    &label,
                    &timeline.warnings,
                    &timeline.retimed,
                    &timeline.rate_mismatch,
                ),
                clips: group_clips(timeline.intervals),
                referenced: timeline.referenced,
                name: timeline.name,
                included: position == chosen,
            }
        })
        .collect();

    if sequences
        .iter()
        .all(|sequence| sequence.clips.is_empty() && sequence.referenced.is_empty())
    {
        return invalid("Timeline không có clip nào");
    }
    TimelineInspection::Valid { sequences }
}

/// Gom các đoạn theo file gốc: mỗi file media một `ClipFacts`, giữ thứ tự xuất hiện.
fn group_clips(ranges: impl IntoIterator<Item = SourceRange>) -> Vec<ClipFacts> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut clips: Vec<ClipFacts> = Vec::new();
    for range in ranges {
        let position = *index
            .entry(paths::normalize(&range.source))
            .or_insert_with(|| {
                clips.push(new_clip(range.source.clone()));
                clips.len() - 1
            });
        let clip = &mut clips[position];
        if clip.total_secs <= 0.0 {
            clip.total_secs = range.total_secs.unwrap_or(0.0);
        }
        clip.segments.push((range.start, range.end));
    }
    for clip in &mut clips {
        clip.segments.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    clips
}

fn new_clip(source: PathBuf) -> ClipFacts {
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
        .unwrap_or_else(|| source.to_string_lossy().into_owned());

    ClipFacts {
        name,
        source_found: metadata.is_some(),
        size_mb: metadata.map_or(0.0, |meta| meta.len() as f64 / BYTES_PER_MB),
        total_secs: 0.0,
        segments: Vec::new(),
        source,
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Ghi chú khi đọc timeline, hiện trong nhật ký khi chuyển đổi.
fn notes(
    file: &str,
    warnings: &[String],
    time_remap: &[String],
    rate_mismatch: &[String],
) -> Vec<LogLine> {
    let mut notes: Vec<LogLine> = warnings
        .iter()
        .map(|warning| LogLine::new(Tone::Warning, format!("{file}: {warning}")))
        .collect();
    if !time_remap.is_empty() {
        notes.push(LogLine::new(
            Tone::Info,
            format!(
                "{file}: đã tính lại điểm cắt cho {} file dùng Time Remap: {}",
                time_remap.len(),
                time_remap.join(", ")
            ),
        ));
    }
    if !rate_mismatch.is_empty() {
        notes.push(LogLine::new(
            Tone::Info,
            format!(
                "{file}: {} file khác FPS dự án, đã quy đổi theo timeline: {}",
                rate_mismatch.len(),
                rate_mismatch.join(", ")
            ),
        ));
    }
    notes
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Độ nới ở mỗi mép đoạn (giây) khi đối chiếu. Resolve ghi `<in>` của XML là khung nguyên nên
    /// lệch 1–2 khung; DRP làm tròn ra ngoài tới khung timeline, ở đoạn tua nhanh một khung là vài
    /// khung nguồn. Lệch cỡ một transition (0,5 s trở lên) vẫn bị bắt.
    const XML_SLACK: f64 = 0.1;
    const DRP_SLACK: f64 = 0.2;

    fn sequences(path: &Path) -> Vec<SequenceFacts> {
        match inspect(path) {
            TimelineInspection::Valid { sequences } => sequences,
            TimelineInspection::Invalid { reason } => panic!("{}: {reason}", path.display()),
            TimelineInspection::Recognized { .. } => panic!("{}: chưa đọc được", path.display()),
        }
    }

    /// Đường dẫn media đầy đủ (bỏ các mục chỉ có tên file).
    fn media_paths(sequence: &SequenceFacts) -> HashSet<String> {
        sequence
            .referenced
            .iter()
            .map(|path| paths::normalize(path))
            .filter(|path| path.contains('/'))
            .collect()
    }

    fn merged(segments: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut sorted = segments.to_vec();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (start, end) in sorted {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }
        merged
    }

    fn length(segments: &[(f64, f64)]) -> f64 {
        merged(segments)
            .iter()
            .map(|(start, end)| end - start)
            .sum()
    }

    /// Số giây của `wanted` không nằm trong `covering` (đã nới `slack` ở mỗi mép).
    fn uncovered(wanted: &[(f64, f64)], covering: &[(f64, f64)], slack: f64) -> f64 {
        let widened: Vec<(f64, f64)> = covering
            .iter()
            .map(|(start, end)| (start - slack, end + slack))
            .collect();
        let covered: f64 = merged(wanted)
            .iter()
            .flat_map(|a| {
                merged(&widened)
                    .into_iter()
                    .map(move |b| (a.1.min(b.1) - a.0.max(b.0)).max(0.0))
            })
            .sum();
        length(wanted) - covered
    }

    /// Tên timeline trong XML, bỏ đuôi " (Resolve)".
    fn xml_sequence_name(path: &Path) -> String {
        let text = std::fs::read_to_string(path).unwrap();
        let options = roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        };
        let document = roxmltree::Document::parse_with_options(&text, options).unwrap();
        let name = document
            .descendants()
            .find(|node| node.has_tag_name("sequence"))
            .and_then(|sequence| sequence.children().find(|c| c.has_tag_name("name")))
            .and_then(|name| name.text())
            .expect("XML có <sequence><name>");
        name.trim_end_matches(" (Resolve)").to_string()
    }

    /// Đối chiếu trên dữ liệu thật: xuất một timeline ra FCP7 XML, lưu dự án `.drp`, rồi chạy
    /// `PEACLEAN_XML=a.xml PEACLEAN_DRP=a.drp cargo test golden -- --ignored --nocapture`.
    /// Hai bộ đọc phải dùng cùng tập media và cho cùng các đoạn (sai khác do làm tròn khung).
    #[test]
    #[ignore = "cần PEACLEAN_XML và PEACLEAN_DRP"]
    fn golden_drp_and_xml_agree() {
        let file = |variable| PathBuf::from(std::env::var_os(variable).expect(variable));
        let (xml, drp) = (file("PEACLEAN_XML"), file("PEACLEAN_DRP"));
        let wanted = xml_sequence_name(&xml);
        let from_xml = sequences(&xml).remove(0);
        let from_drp = sequences(&drp)
            .into_iter()
            .find(|sequence| sequence.name == wanted)
            .unwrap_or_else(|| panic!("dự án không có timeline “{wanted}”"));
        for note in &from_drp.notes {
            println!("{}", note.text);
        }

        assert_eq!(media_paths(&from_xml), media_paths(&from_drp));
        assert_eq!(from_xml.clips.len(), from_drp.clips.len());

        let drp_clips: HashMap<String, &ClipFacts> = from_drp
            .clips
            .iter()
            .map(|clip| (paths::normalize(&clip.source), clip))
            .collect();
        let (mut xml_total, mut drp_total) = (0.0, 0.0);
        let mut problems = Vec::new();
        for clip in &from_xml.clips {
            let other = drp_clips[&paths::normalize(&clip.source)];
            xml_total += length(&clip.segments);
            drp_total += length(&other.segments);
            let only_xml = uncovered(&clip.segments, &other.segments, XML_SLACK);
            let only_drp = uncovered(&other.segments, &clip.segments, DRP_SLACK);
            if only_xml > 1e-6 || only_drp > 1e-6 {
                problems.push((clip.name.clone(), only_xml, only_drp));
            }
            assert!(
                (clip.total_secs - other.total_secs).abs() < 0.1,
                "{}",
                clip.name
            );
        }
        println!(
            "{wanted}: {} file, XML {xml_total:.1} s, DRP {drp_total:.1} s",
            from_drp.clips.len()
        );
        assert!(
            problems.is_empty(),
            "(file, chỉ XML, chỉ DRP): {problems:?}"
        );
    }
}
