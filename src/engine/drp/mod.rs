//! Đọc dự án DaVinci Resolve (`.drp`): file ZIP chứa XML, phần lớn chi tiết nằm trong các blob
//! nhị phân. Định dạng không có tài liệu (dịch ngược từ dự án của Resolve 21.2), nên bộ đọc theo
//! nguyên tắc: chỗ nào không tính chính xác được thì lấy cả file và cảnh báo, không đọc được
//! timeline thì báo lỗi cả dự án, vì trang Dọn dẹp di chuyển file dựa trên kết quả này.
//!
//! Mỗi đoạn dùng gồm cả phần hiện trên màn hình trong lúc chuyển cảnh. Mặc định chỉ tính một
//! timeline (xem [`default_timeline`]).

mod archive;
mod blob;
#[cfg(test)]
pub(crate) mod fixture;
mod pool;
mod retime;
mod sequence;

use std::collections::HashSet;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use roxmltree::Node;

use super::models::SourceRange;
use archive::Archive;
use pool::{Pool, PoolItem, TimelineRef};
use retime::TimeMap;
use sequence::{Item, Sequences};

/// Một timeline của dự án.
#[derive(Debug, Default)]
pub struct Timeline {
    pub name: String,
    /// Thời điểm tạo (giây Unix), nếu dự án có ghi.
    pub created: Option<i64>,
    /// Đang được lồng (compound) trong một timeline khác.
    pub nested: bool,
    /// Các đoạn dùng trên track video.
    pub intervals: Vec<SourceRange>,
    /// Mọi media mà timeline dùng (video, audio, timeline lồng): không bao giờ coi là thừa.
    pub referenced: Vec<PathBuf>,
    pub warnings: Vec<String>,
    /// Tên các file có đoạn đổi tốc độ.
    pub retimed: Vec<String>,
    /// Tên các file khác FPS với timeline.
    pub rate_mismatch: Vec<String>,
}

/// Mọi timeline của dự án, sắp theo thời điểm tạo (mới nhất đứng cuối).
pub fn read(path: &Path) -> Result<Vec<Timeline>, String> {
    let mut archive = Archive::open(path)?;

    let mut pool = Pool::default();
    for name in archive.entries("MediaPool/", "MpFolder.xml") {
        let xml = archive.xml(&name)?;
        pool.add_folder(&xml).ok_or("Không đọc được media pool")?;
    }
    if pool.timelines.is_empty() {
        return Err("Không tìm thấy timeline nào trong dự án".to_string());
    }

    let mut sequences = Sequences::new();
    for name in archive.entries("SeqContainer/", ".xml") {
        let xml = archive.xml(&name)?;
        sequence::add_container(&mut sequences, &xml).ok_or("File dự án bị hỏng")?;
    }

    let project = Project { pool, sequences };
    let mut inside = HashSet::new();
    let mut timelines = Vec::new();
    for reference in &project.pool.timelines {
        let timeline = project.timeline(reference, &mut inside)?;
        timelines.push((&reference.sequence, timeline));
    }
    let mut timelines: Vec<Timeline> = timelines
        .into_iter()
        .map(|(sequence, mut timeline)| {
            timeline.nested = inside.contains(sequence);
            timeline
        })
        .collect();
    timelines.sort_by_key(|timeline| timeline.created);
    Ok(timelines)
}

/// Vị trí của timeline được tính khi mới nạp: cái tạo sau cùng (thường là bản dựng mới nhất),
/// bỏ qua timeline không có clip video và timeline đang được lồng trong timeline khác.
/// `timelines` đã sắp theo thời điểm tạo.
pub fn default_timeline(timelines: &[Timeline]) -> usize {
    let has_video = |timeline: &Timeline| !timeline.intervals.is_empty();
    timelines
        .iter()
        .rposition(|timeline| has_video(timeline) && !timeline.nested)
        .or_else(|| timelines.iter().rposition(has_video))
        .unwrap_or_else(|| timelines.len().saturating_sub(1))
}

struct Project {
    pool: Pool,
    sequences: Sequences,
}

/// Khoảng `[from, to)` của một transition, tính bằng khung hình của timeline.
type Span = (f64, f64);

impl Project {
    /// Đọc một timeline; `inside` nhận các sequence được lồng trong nó.
    fn timeline(
        &self,
        reference: &TimelineRef,
        inside: &mut HashSet<String>,
    ) -> Result<Timeline, String> {
        let failed = || format!("Không đọc được timeline “{}”", reference.name);
        let tracks = self.sequences.get(&reference.sequence).ok_or_else(failed)?;
        let fps = reference.fps.filter(|fps| *fps > 0.0).ok_or_else(failed)?;

        let mut timeline = Timeline {
            name: reference.name.clone(),
            created: reference.created,
            ..Timeline::default()
        };
        let mut nested_seen = HashSet::from([reference.sequence.clone()]);
        for track in tracks {
            let transitions: Vec<Span> = track
                .items
                .iter()
                .filter(|item| item.is_transition)
                .filter_map(|item| Some((item.start?, item.start? + item.duration?)))
                .collect();

            for item in track.items.iter().filter(|item| !item.is_transition) {
                let (pooled, path) = self.mark_used(&mut timeline, item);
                if let Some(nested) = pooled.and_then(|pooled| pooled.sequence.as_ref()) {
                    self.add_nested(&mut timeline, &item.name, nested, &mut nested_seen)?;
                    continue;
                }
                if !track.is_video {
                    continue;
                }
                let Some(source) = path else {
                    // Generator, title, adjustment clip không có file nguồn: bình thường.
                    if item.media_ref.is_some() && !pooled.is_some_and(|p| p.is_generator) {
                        timeline.warnings.push(format!(
                            "Không xác định được file nguồn của “{}”",
                            item.name
                        ));
                    }
                    continue;
                };
                let total = pooled.and_then(|pooled| pooled.total_secs);
                add_clip(&mut timeline, item, source, total, fps, &transitions);
            }
        }

        nested_seen.remove(&reference.sequence);
        inside.extend(nested_seen);

        dedup(&mut timeline.referenced);
        dedup(&mut timeline.warnings);
        dedup(&mut timeline.retimed);
        dedup(&mut timeline.rate_mismatch);
        Ok(timeline)
    }

    /// Ghi nhận mọi media mà item nhắc tới là đã dùng, rồi trả về item trong media pool và đường
    /// dẫn chính của nó.
    fn mark_used(
        &self,
        timeline: &mut Timeline,
        item: &Item,
    ) -> (Option<&PoolItem>, Option<PathBuf>) {
        let lookup = |id: &String| self.pool.items.get(id);
        let pooled = item.media_ref.as_ref().and_then(lookup);
        let path = pooled
            .and_then(|pooled| pooled.path.clone())
            .or_else(|| item.file_path.clone());

        let used = &mut timeline.referenced;
        used.extend(path.clone());
        // Đường dẫn cũ từ trước khi relink trùng tên file; khác tên thì giữ cả hai cho chắc.
        if let Some(recorded) = &item.file_path {
            if path.as_ref().and_then(|path| path.file_name()) != recorded.file_name() {
                used.push(recorded.clone());
            }
        }
        used.extend(item.other_paths.iter().cloned());
        let others = item.other_refs.iter().filter_map(lookup);
        for other in pooled.into_iter().chain(others) {
            used.extend(other.path.iter().chain(&other.extra_paths).cloned());
        }
        (pooled, path)
    }

    /// Compound clip hoặc timeline lồng: chưa cắt theo đoạn được dùng, nên lấy cả file của mọi
    /// clip video bên trong.
    fn add_nested(
        &self,
        timeline: &mut Timeline,
        label: &str,
        sequence: &str,
        seen: &mut HashSet<String>,
    ) -> Result<(), String> {
        if !seen.insert(sequence.to_string()) {
            return Ok(());
        }
        let tracks = self
            .sequences
            .get(sequence)
            .ok_or_else(|| format!("Không đọc được nội dung của “{label}”"))?;
        timeline.warnings.push(format!(
            "“{label}” là compound clip hoặc timeline lồng: lấy cả file của các clip bên trong"
        ));
        for track in tracks {
            for item in track.items.iter().filter(|item| !item.is_transition) {
                let (pooled, path) = self.mark_used(timeline, item);
                if let Some(nested) = pooled.and_then(|pooled| pooled.sequence.as_ref()) {
                    self.add_nested(timeline, &item.name, nested, seen)?;
                } else if let (true, Some(source), Some(total)) =
                    (track.is_video, path, pooled.and_then(|p| p.total_secs))
                {
                    timeline.intervals.push(SourceRange {
                        source,
                        start: 0.0,
                        end: total,
                        total_secs: Some(total),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Thêm đoạn dùng của một item video.
fn add_clip(
    timeline: &mut Timeline,
    item: &Item,
    source: PathBuf,
    total_secs: Option<f64>,
    fps: f64,
    transitions: &[Span],
) {
    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| item.name.clone());
    if item.media_fps.is_some_and(|own| (own - fps).abs() > 0.01) {
        timeline.rate_mismatch.push(file_name.clone());
    }

    let (start, end) = match used_range(item, total_secs, fps, transitions) {
        Some((start, end, retimed)) => {
            if retimed {
                timeline.retimed.push(file_name);
            }
            (start, end)
        }
        None => match total_secs {
            Some(total) => {
                timeline.warnings.push(format!(
                    "Không tính được đoạn dùng của “{file_name}”: lấy cả file"
                ));
                (0.0, total)
            }
            None => {
                timeline.warnings.push(format!(
                    "Không tính được đoạn dùng của “{file_name}”: không xuất đoạn cắt"
                ));
                return;
            }
        },
    };
    timeline.intervals.push(SourceRange {
        source,
        start,
        end,
        total_secs,
    });
}

/// Đoạn `(start, end)` giây trên file gốc mà item hiện trên màn hình, và item có đổi tốc độ
/// không. `None` nếu dữ liệu không đủ hoặc ở dạng chưa gặp.
fn used_range(
    item: &Item,
    total_secs: Option<f64>,
    fps: f64,
    transitions: &[Span],
) -> Option<(f64, f64, bool)> {
    let (start, duration, source_in) = (item.start?, item.duration?, item.source_in?);
    if duration <= 0.0 {
        return None;
    }
    // Transition ở đầu hoặc đuôi item làm nó hiện thêm ngoài điểm cắt, kể cả khi transition
    // chỉ chạm đúng điểm cắt (căn đầu hoặc căn cuối).
    let end = start + duration;
    let head = transitions
        .iter()
        .filter(|(from, to)| *from < start && start <= *to)
        .map(|(from, _)| start - from)
        .fold(0.0, f64::max);
    let tail = transitions
        .iter()
        .filter(|(from, to)| *from <= end && end < *to)
        .map(|(_, to)| to - end)
        .fold(0.0, f64::max);

    let map = retime::decode(&item.time_map)?;
    if let (
        TimeMap::Identity {
            length: Some(length),
        },
        Some(total),
    ) = (&map, total_secs)
    {
        // Đường cong "không đổi tốc độ" phải dài bằng file; lệch là dạng chưa hiểu.
        if (length - total).abs() > (total * 0.02).max(0.5) {
            return None;
        }
    }

    // Làm tròn ra ngoài tới khung của timeline (`In` có thể lẻ; 1e-6 để bỏ sai số số thực).
    let first = (source_in - head + 1e-6).floor();
    let last = (source_in + duration + tail - 1e-6).ceil();
    let (low, high) = map.source_range(first / fps, last / fps);
    let frame = 1.0 / item.media_fps.filter(|own| *own > 0.0).unwrap_or(fps);
    let low = low.max(0.0);
    let mut high = high.min(total_secs.unwrap_or(f64::INFINITY));
    // Đứng khung: vẫn cần ít nhất một khung hình.
    if high - low < frame {
        high = low + frame;
    }
    Some((low, high, matches!(map, TimeMap::Curve(_))))
}

/// Bỏ phần tử trùng, giữ thứ tự xuất hiện.
fn dedup<T: Clone + Eq + Hash>(values: &mut Vec<T>) {
    let mut seen = HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// Chữ (đã cắt khoảng trắng) của thẻ con; `None` nếu không có thẻ đó.
fn child_text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    Some(child(node, name)?.text().unwrap_or_default().trim())
}

/// Đường dẫn Windows (`E:\…`, `\\máy\…`) viết lại bằng `/`, để chạy được cả trên macOS/Linux và
/// trùng với đường dẫn đọc từ XML.
fn native_path(text: &str) -> PathBuf {
    if text.starts_with("\\\\") || text.as_bytes().get(1) == Some(&b':') {
        PathBuf::from(text.replace('\\', "/"))
    } else {
        PathBuf::from(text)
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{self, Scratch};
    use super::*;

    fn close(interval: &SourceRange, name: &str, start: f64, end: f64) {
        assert_eq!(interval.source.file_name().unwrap(), name);
        assert!(
            (interval.start - start).abs() < 1e-6 && (interval.end - end).abs() < 1e-6,
            "{name}: ({}, {}) != ({start}, {end})",
            interval.start,
            interval.end
        );
    }

    #[test]
    fn a_project_yields_every_timeline_with_on_screen_ranges() {
        let scratch = Scratch::new("drp_read");
        let drp = fixture::project(&scratch.0);

        let timelines = read(&drp).unwrap();
        // Sắp theo thời điểm tạo.
        let names: Vec<&str> = timelines.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Assembly", "Final", "Empty"]);
        // Mặc định là "Final": "Empty" mới hơn nhưng rỗng, "Assembly" nằm bên trong nó.
        assert!(timelines[0].nested && !timelines[1].nested);
        assert_eq!(default_timeline(&timelines), 1);
        assert!(timelines[2].intervals.is_empty());

        let cut = &timelines[0];
        assert_eq!(cut.intervals.len(), 3, "{:?}", cut.warnings);
        // Transition 20 khung đặt giữa điểm cắt: clip trước thêm đuôi, clip sau thêm đầu.
        close(&cut.intervals[0], "A.mp4", 10.0, 14.4);
        // `In` = 500,5 khung: làm tròn ra ngoài thành 490..551.
        close(&cut.intervals[1], "B.mp4", 19.6, 22.04);
        // Phát ngược: y = 100 - x.
        close(&cut.intervals[2], "A.mp4", 88.0, 90.0);
        assert_eq!(cut.intervals[2].total_secs, Some(100.0));
        assert_eq!(cut.retimed, ["A.mp4"]);
        assert_eq!(cut.rate_mismatch, ["B.mp4"]);
        assert!(cut.warnings.is_empty(), "{:?}", cut.warnings);

        // Audio đã relink: đường dẫn lấy từ media pool, không phải từ item.
        let music = scratch.path("music/song.mp3");
        assert!(cut.referenced.contains(&music), "{:?}", cut.referenced);
        assert!(!cut.referenced.contains(&scratch.path("old/song.mp3")));
        assert!(!cut.referenced.contains(&scratch.path("footage/C.mp4")));

        // "Final" lồng "Assembly": lấy cả file của các clip bên trong.
        let finale = &timelines[1];
        close(&finale.intervals[0], "C.mp4", 0.0, 1.0);
        assert!(finale.referenced.contains(&music));
        assert_eq!(finale.warnings.len(), 1, "{:?}", finale.warnings);
        assert!(finale
            .intervals
            .iter()
            .skip(1)
            .all(|i| i.start == 0.0 && i.end == 100.0));
    }

    #[test]
    fn transitions_that_only_touch_the_cut_still_extend_the_clip() {
        let item = Item {
            start: Some(100.0),
            duration: Some(50.0),
            source_in: Some(200.0),
            ..Item::default()
        };
        let range = |transition| used_range(&item, None, 25.0, &[transition]).map(|r| (r.0, r.1));
        // Căn cuối ở đầu clip, căn đầu ở đuôi clip: clip hiện suốt transition.
        assert_eq!(range((80.0, 100.0)), Some((7.2, 10.0)));
        assert_eq!(range((150.0, 170.0)), Some((8.0, 10.8)));
        // Fade vào, fade ra nằm trọn trong clip: không thêm gì.
        assert_eq!(range((100.0, 120.0)), Some((8.0, 10.0)));
        assert_eq!(range((130.0, 150.0)), Some((8.0, 10.0)));
    }

    #[test]
    fn files_that_are_not_projects_are_rejected() {
        let scratch = Scratch::new("drp_bad");
        let text = scratch.file("fake.drp", "không phải zip");
        assert_eq!(read(&text).unwrap_err(), "Không phải file dự án Resolve");
        let empty = fixture::zip(&scratch, "empty.drp", &[("project.xml", "<a/>")]);
        assert_eq!(
            read(&empty).unwrap_err(),
            "Không tìm thấy timeline nào trong dự án"
        );
    }

    #[test]
    fn windows_paths_use_forward_slashes() {
        assert_eq!(native_path("E:\\A\\b.mp4"), PathBuf::from("E:/A/b.mp4"));
        assert_eq!(
            native_path("/Volumes/a\\b.mov"),
            PathBuf::from("/Volumes/a\\b.mov")
        );
    }
}
