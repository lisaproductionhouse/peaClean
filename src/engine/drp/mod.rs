//! Đọc file dự án DaVinci Resolve (`.drp`): một file ZIP chứa XML, mỗi timeline một phần.
//!
//! Định dạng nội bộ, không có tài liệu chính thức; cách đọc đã được đối chiếu với FCP7 XML xuất từ
//! cùng timeline (Resolve 21). Chỉ đọc, không ghi gì vào file dự án.

mod blob;
mod pool;
mod retime;
mod sequence;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use roxmltree::Node;

use super::models::{Cut, Extracted};
use blob::Value;
use pool::Pool;
use retime::Timemap;
use sequence::{Clip, Sequences};

const BROKEN: &str = "File .drp bị lỗi";
const DEFAULT_FPS: f64 = 25.0;
/// Chặn một mục zip "bung" quá lớn.
const MAX_XML_BYTES: u64 = 512 * 1024 * 1024;

/// Một timeline trong dự án.
pub struct DrpTimeline {
    pub name: String,
    /// `None` khi file không chứa nội dung của timeline.
    pub content: Option<Extracted>,
    /// Số clip không đọc được nội dung: file bên trong có thể bị coi nhầm là chưa dùng.
    pub unresolved: u32,
}

/// Đọc mọi timeline của dự án, theo thứ tự trong media pool. Lỗi là một dòng ngắn cho người dùng.
pub fn read_project(path: &Path) -> Result<Vec<DrpTimeline>, &'static str> {
    let file = File::open(path).map_err(|_| "Không đọc được file")?;
    let mut archive =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|_| "Không phải file .drp")?;

    // Thư mục gốc của media pool đọc trước để timeline ở đó đứng đầu danh sách.
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let name = archive
            .by_index(index)
            .map_err(|_| BROKEN)?
            .name()
            .replace('\\', "/");
        let is_pool = name.starts_with("MediaPool/");
        if name.ends_with(".xml") && (is_pool || name.starts_with("SeqContainer/")) {
            entries.push((name.matches('/').count(), name, index, is_pool));
        }
    }
    entries.sort();

    let mut project = Project::default();
    for (_, _, index, is_pool) in entries {
        let mut text = String::new();
        archive
            .by_index(index)
            .map_err(|_| BROKEN)?
            .take(MAX_XML_BYTES)
            .read_to_string(&mut text)
            .map_err(|_| BROKEN)?;
        project.read(&text, is_pool)?;
    }
    project.timelines()
}

#[derive(Default)]
struct Project {
    pool: Pool,
    sequences: Sequences,
}

/// Những gì gặp phải khi lần theo mọi file mà một sequence đụng tới.
#[derive(Default)]
struct Usage {
    files: Vec<PathBuf>,
    /// Sequence và mục media pool đã xét (tránh vòng lặp).
    seen: HashSet<String>,
    unresolved: u32,
}

impl Project {
    fn read(&mut self, text: &str, is_pool: bool) -> Result<(), &'static str> {
        let text = fix_tags(text.trim_start_matches('\u{FEFF}'));
        let options = roxmltree::ParsingOptions::default();
        let document =
            roxmltree::Document::parse_with_options(&text, options).map_err(|_| BROKEN)?;
        if is_pool {
            self.pool.read(&document);
        } else {
            sequence::read(&document, &mut self.sequences);
        }
        Ok(())
    }

    fn timelines(&self) -> Result<Vec<DrpTimeline>, &'static str> {
        if self.pool.timelines.is_empty() {
            return Err("Không có timeline nào trong file");
        }

        // Sequence không phải timeline là ruột của compound/multicam clip: file bên trong được
        // tính là đang dùng cho mọi timeline, kể cả khi không lần ra được nơi dùng nó.
        let listed: HashSet<&str> = self
            .pool
            .timelines
            .iter()
            .map(|timeline| timeline.sequence.as_str())
            .collect();
        let mut inner = Usage::default();
        for id in self.sequences.keys() {
            if !listed.contains(id.as_str()) {
                self.follow_sequence(id, &mut inner);
            }
        }

        Ok(self
            .pool
            .timelines
            .iter()
            .map(|timeline| self.timeline(timeline, &inner.files))
            .collect())
    }

    fn timeline(&self, timeline: &pool::Timeline, inner_files: &[PathBuf]) -> DrpTimeline {
        let mut result = DrpTimeline {
            name: timeline.name.clone(),
            content: None,
            unresolved: 0,
        };
        let Some(tracks) = self.sequences.get(&timeline.sequence) else {
            return result;
        };
        let fps = timeline.fps.unwrap_or(DEFAULT_FPS);
        let mut found = Extracted::default();
        if timeline.fps.is_none() {
            found
                .warnings
                .push(format!("Không đọc được FPS timeline, tạm tính {DEFAULT_FPS} fps"));
        }

        let mut nested = 0;
        let mut check = Vec::new();
        for track in tracks.iter().filter(|track| track.video) {
            for clip in &track.clips {
                let item = clip.media_ref.as_deref().and_then(|id| self.pool.get(id));
                let Some(path) = clip.path.as_deref().or_else(|| item?.path.as_deref()) else {
                    if item.is_some_and(|item| !item.sequences.is_empty()) {
                        nested += 1;
                    }
                    continue;
                };
                let source = system_path(path);
                let name = source
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| clip.name.clone());

                let (head, tail) =
                    overlap(&track.transitions, clip.start, clip.start + clip.duration);
                let from = (clip.source_in - head).max(0.0) / fps;
                let to = (clip.source_in + clip.duration + tail) / fps;
                let (start, mut end) = match retime::parse(&clip.timemap) {
                    Timemap::Linear => (from, to),
                    Timemap::Curve(points) => {
                        found.time_remap.push(name.clone());
                        if retime::is_smoothed(&points) {
                            check.push(name.clone());
                        }
                        let (low, high) = retime::range(&points, from, to);
                        // Chạy ngược thì khung ở đầu trên còn kéo dài thêm một khung hình.
                        let backwards =
                            retime::value_at(&points, from) > retime::value_at(&points, to);
                        let extra = if backwards { 1.0 / fps } else { 0.0 };
                        (low.max(0.0), high + extra)
                    }
                    Timemap::Unknown => {
                        check.push(name.clone());
                        (from, to)
                    }
                };
                // Freeze frame: nới thành đúng một khung hình để đoạn cắt không rỗng.
                if end <= start + 1e-9 {
                    end = start + 1.0 / item.and_then(|item| item.fps).unwrap_or(fps);
                }

                if item
                    .and_then(|item| item.fps)
                    .is_some_and(|rate| (rate - fps).abs() > 0.01)
                {
                    found.rate_mismatch.push(name);
                }
                found.cuts.push(Cut {
                    source,
                    label: clip.name.clone(),
                    start,
                    end,
                    file_secs: item.and_then(|item| item.duration_secs),
                });
            }
        }

        let mut usage = Usage::default();
        self.follow_sequence(&timeline.sequence, &mut usage);
        // Timeline rỗng thì để rỗng hẳn: nó không đủ để đối chiếu khi dọn dẹp.
        let empty =
            found.cuts.is_empty() && usage.files.is_empty() && usage.unresolved == 0 && nested == 0;
        found.referenced = usage.files;
        if !empty {
            found.referenced.extend(inner_files.iter().cloned());
        }
        found.referenced.sort();
        found.referenced.dedup();

        for names in [&mut found.time_remap, &mut found.rate_mismatch, &mut check] {
            names.sort();
            names.dedup();
        }
        if nested > 0 {
            found.warnings.push(format!(
                "{nested} clip lồng (timeline/compound/multicam): chưa tính được đoạn cắt bên trong"
            ));
        }
        if usage.unresolved > 0 {
            found.warnings.push(format!(
                "{} clip chưa đọc được nội dung: file bên trong có thể bị tính là chưa dùng",
                usage.unresolved
            ));
        }
        if !check.is_empty() {
            found.warnings.push(format!(
                "Đổi tốc độ dạng mượt hoặc không đọc được, hãy kiểm tra đoạn cắt: {}",
                check.join(", ")
            ));
        }

        result.content = Some(found);
        result.unresolved = usage.unresolved;
        result
    }

    /// Mọi file mà sequence đụng tới, kể cả qua timeline lồng, compound và composition Fusion.
    fn follow_sequence(&self, id: &str, usage: &mut Usage) {
        if !usage.seen.insert(id.to_string()) {
            return;
        }
        let Some(tracks) = self.sequences.get(id) else {
            usage.unresolved += 1;
            return;
        };
        for track in tracks {
            usage
                .files
                .extend(track.paths.iter().map(|path| system_path(path)));
            for reference in &track.refs {
                self.follow_item(reference, usage);
            }
            for composition in &track.compositions {
                self.follow_composition(composition, usage);
            }
            usage.unresolved += track.broken;
            usage.unresolved +=
                track.clips.iter().filter(|clip| self.is_unreadable(clip)).count() as u32;
        }
    }

    fn follow_item(&self, id: &str, usage: &mut Usage) {
        let Some(item) = self.pool.get(id) else {
            return;
        };
        if !usage.seen.insert(format!("item:{id}")) {
            return;
        }
        usage.files.extend(item.path.as_deref().map(system_path));
        for sequence in &item.sequences {
            self.follow_sequence(sequence, usage);
        }
        for composition in &item.compositions {
            self.follow_composition(composition, usage);
        }
    }

    fn follow_composition(&self, hex: &str, usage: &mut Usage) {
        let Some(map) = blob::hex(hex)
            .and_then(|data| blob::unzlib(&data))
            .and_then(|data| blob::qt_map(&data))
        else {
            usage.unresolved += 1;
            return;
        };
        for (key, value) in &map {
            if key.ends_with("_mediaIdList") {
                let Value::List(ids) = value else {
                    continue;
                };
                for id in ids {
                    match id {
                        Value::Text(id) => self.follow_item(id, usage),
                        Value::Bytes(id) => self.follow_item(&String::from_utf8_lossy(id), usage),
                        _ => {}
                    }
                }
            } else if key.ends_with("_data") {
                let text = match value {
                    Value::Bytes(raw) => String::from_utf8_lossy(raw),
                    Value::Text(text) => Cow::Borrowed(text.as_str()),
                    _ => continue,
                };
                usage
                    .files
                    .extend(lua_filenames(&text).iter().map(|path| system_path(path)));
            }
        }
    }

    /// Clip có trỏ tới media pool nhưng không biết được nó dùng file nào.
    fn is_unreadable(&self, clip: &Clip) -> bool {
        if clip.path.is_some() {
            return false;
        }
        // Không trỏ tới đâu: Adjustment Clip, tiêu đề... không dùng file.
        let Some(reference) = &clip.media_ref else {
            return false;
        };
        match self.pool.get(reference) {
            Some(item) => !(item.generator || item.path.is_some() || !item.sequences.is_empty()),
            None => true,
        }
    }
}

/// Phần clip `[start, end]` còn hiện thêm ở đầu và cuối vì chuyển cảnh (khung hình timeline).
fn overlap(transitions: &[(f64, f64)], start: f64, end: f64) -> (f64, f64) {
    let mut head: f64 = 0.0;
    let mut tail: f64 = 0.0;
    for &(from, to) in transitions {
        if from <= start && start <= to {
            head = head.max(start - from);
        }
        if from <= end && end <= to {
            tail = tail.max(to - end);
        }
    }
    (head, tail)
}

/// `MediaFilePath` là đường dẫn hệ thống. Đường dẫn Windows đổi sang dấu `/` như trong FCP7 XML,
/// để tên file vẫn tách đúng khi mở dự án trên máy khác.
fn system_path(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let windows = text.starts_with("\\\\")
        || (bytes.len() > 2 && bytes[1] == b':' && bytes[2] == b'\\');
    if windows {
        PathBuf::from(text.replace('\\', "/"))
    } else {
        PathBuf::from(text)
    }
}

/// Đường dẫn file mà composition Fusion đọc (`Filename = "..."`, chuỗi kiểu Lua).
fn lua_filenames(text: &str) -> Vec<String> {
    const KEY: &str = "Filename = \"";
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(KEY) {
        rest = &rest[at + KEY.len()..];
        let mut value = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => value.extend(chars.next()),
                _ => value.push(c),
            }
        }
        if !value.is_empty() {
            found.push(value);
        }
    }
    found
}

/// Text của thẻ con trực tiếp, đã cắt khoảng trắng; `None` nếu thiếu hoặc rỗng.
fn child_text<'a>(node: Node<'a, '_>, tag: &str) -> Option<&'a str> {
    node.children()
        .find(|child| child.has_tag_name(tag))
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// Resolve ghi tên thẻ kiểu C++ (`<ListMgt::LmVersionTable>`), không phải XML hợp lệ: đổi `::`
/// trong tên thẻ thành `.`.
fn fix_tags(xml: &str) -> Cow<'_, str> {
    if !xml.contains("::") {
        return Cow::Borrowed(xml);
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(open) = rest.find('<') {
        let slash = usize::from(rest[open + 1..].starts_with('/'));
        let name_at = open + 1 + slash;
        let name_len = rest[name_at..]
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')))
            .unwrap_or(rest.len() - name_at);
        out.push_str(&rest[..name_at]);
        out.push_str(&rest[name_at..name_at + name_len].replace("::", "."));
        rest = &rest[name_at + name_len..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_of(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// `MediaTimemapBA` với các keyframe (x, y) giây, protobuf không nén.
    fn timemap(points: &[(f64, f64)]) -> String {
        let mut proto = Vec::new();
        for (x, y) in points {
            proto.extend([0x0a, 18, 0x09]);
            proto.extend(x.to_le_bytes());
            proto.push(0x11);
            proto.extend(y.to_le_bytes());
        }
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 1];
        let key: Vec<u8> = "KeyframesBA"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        data.extend((key.len() as u32).to_be_bytes());
        data.extend(key);
        data.extend([0, 0, 0, 12, 0]);
        data.extend((proto.len() as u32 + 1).to_be_bytes());
        data.push(0x80);
        data.extend(proto);
        hex_of(&data)
    }

    fn timeline_item(id: &str, name: &str, sequence: &str) -> String {
        format!(
            "<Element><Sm2MpTimelineClip DbId=\"{id}\"><TimelineSharedHandle>\
             <Sm2Timeline DbId=\"tl-{id}\"><Name>{name}</Name><Sequence>\
             <Sm2Sequence DbId=\"{sequence}\"><FrameRate>0000000000003940</FrameRate>\
             </Sm2Sequence></Sequence></Sm2Timeline></TimelineSharedHandle>\
             </Sm2MpTimelineClip></Element>"
        )
    }

    fn clip(name: &str, start: u32, duration: u32, source_in: &str, extra: &str) -> String {
        format!(
            "<Element><Sm2TiVideoClip><Name>{name}</Name><Start>{start}</Start>\
             <Duration>{duration}</Duration><In>{source_in}</In>{extra}\
             <pLmVerTable><ListMgt::LmVersionTable/></pLmVerTable></Sm2TiVideoClip></Element>"
        )
    }

    fn file(path: &str) -> String {
        format!("<MediaFilePath>{path}</MediaFilePath>")
    }

    fn container(sequence: &str, video: &str, audio: &str) -> String {
        let track = |items: &str| {
            format!(
                "<Element><Sm2TiTrack><Sequence>{sequence}</Sequence><Items>{items}</Items>\
                 </Sm2TiTrack></Element>"
            )
        };
        format!(
            "<Sm2SequenceContainer><VideoTrackVec>{}</VideoTrackVec>\
             <AudioTrackVec>{}</AudioTrackVec></Sm2SequenceContainer>",
            track(video),
            track(audio)
        )
    }

    /// Dự án có timeline "Main" (s1), "Nested" (s2) và một compound không lần ra nơi dùng (s3).
    fn project() -> Vec<DrpTimeline> {
        let pool = format!(
            "<Sm2MpFolder DbId=\"f\"><MediaVec>{}{}</MediaVec></Sm2MpFolder>",
            timeline_item("t1", "Main", "s1"),
            timeline_item("t2", "Nested", "s2"),
        );
        let transition = "<Element><Sm2TiTransition><Start>90040</Start><Duration>20</Duration>\
                          </Sm2TiTransition></Element>";
        let video = [
            clip("A", 90000, 50, "100", &file("E:\\CLIP\\A.mp4")),
            transition.to_string(),
            clip("B", 90050, 30, "10", &file("E:\\CLIP\\B.mp4")),
            clip("N", 90080, 30, "0", "<MediaRef>t2</MediaRef>"),
            clip("Adjustment Clip", 90110, 30, "", ""),
            clip(
                "R",
                90140,
                25,
                "0",
                &format!(
                    "{}<MediaTimemapBA>{}</MediaTimemapBA>",
                    file("E:\\CLIP\\R.mp4"),
                    timemap(&[(0.0, 10.0), (10.0, 0.0)])
                ),
            ),
        ]
        .concat();
        let music = clip("M", 90000, 50, "0", &file("E:\\MUSIC\\m.mp3"));

        let mut project = Project::default();
        project.read(&pool, true).unwrap();
        for text in [
            container("s1", &video, &music),
            container(
                "s2",
                &clip("C", 90000, 25, "0", &file("E:\\CLIP\\C.mp4")),
                "",
            ),
            container(
                "s3",
                &clip("D", 90000, 25, "0", &file("E:\\CLIP\\D.mp4")),
                "",
            ),
        ] {
            project.read(&text, false).unwrap();
        }
        project.timelines().unwrap()
    }

    #[test]
    fn lists_every_timeline_in_pool_order() {
        let names: Vec<_> = project().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["Main", "Nested"]);
    }

    #[test]
    fn an_empty_timeline_stays_empty() {
        let mut project = Project::default();
        let pool = format!(
            "<Sm2MpFolder DbId=\"f\"><MediaVec>{}</MediaVec></Sm2MpFolder>",
            timeline_item("t1", "Empty", "s1")
        );
        project.read(&pool, true).unwrap();
        // Sequence s9 không thuộc timeline nào (ruột của một compound đã bỏ).
        let inner = clip("D", 90000, 25, "0", &file("E:\\CLIP\\D.mp4"));
        for text in [container("s1", "", ""), container("s9", &inner, "")] {
            project.read(&text, false).unwrap();
        }
        let content = project.timelines().unwrap().remove(0).content.unwrap();
        assert!(content.cuts.is_empty() && content.referenced.is_empty());
    }

    #[test]
    fn cuts_cover_transitions_and_speed_changes() {
        let timelines = project();
        let cuts = &timelines[0].content.as_ref().unwrap().cuts;
        let ranges: Vec<_> = cuts
            .iter()
            .map(|cut| (cut.label.as_str(), (cut.start * 100.0).round(), (cut.end * 100.0).round()))
            .collect();
        // A kéo tới hết chuyển cảnh (+10 khung), B bắt đầu từ đầu chuyển cảnh (-10 khung).
        // R phát ngược: 10 s - (0..1 s), thêm một khung ở đầu trên.
        assert_eq!(
            ranges,
            [("A", 400.0, 640.0), ("B", 0.0, 160.0), ("R", 900.0, 1004.0)]
        );
        assert_eq!(cuts[0].source, PathBuf::from("E:/CLIP/A.mp4"));
    }

    #[test]
    fn keeps_every_file_the_timeline_touches() {
        // D chỉ nằm trong một sequence không lần ra nơi dùng: vẫn được giữ.
        let timelines = project();
        let used = &timelines[0].content.as_ref().unwrap().referenced;
        for file in [
            "E:/CLIP/A.mp4",
            "E:/CLIP/B.mp4",
            "E:/CLIP/R.mp4",
            "E:/MUSIC/m.mp3",
            "E:/CLIP/C.mp4",
            "E:/CLIP/D.mp4",
        ] {
            assert!(used.contains(&PathBuf::from(file)), "thiếu {file}");
        }
        assert_eq!(timelines[0].unresolved, 0);
        assert!(timelines[0]
            .content
            .as_ref()
            .unwrap()
            .warnings
            .iter()
            .any(|warning| warning.contains("1 clip lồng")));
    }

    #[test]
    fn counts_clips_whose_content_cannot_be_found() {
        let mut project = Project::default();
        project
            .read(
                &format!(
                    "<Sm2MpFolder DbId=\"f\"><MediaVec>{}</MediaVec></Sm2MpFolder>",
                    timeline_item("t1", "Main", "s1")
                ),
                true,
            )
            .unwrap();
        let video = clip("X", 90000, 25, "0", "<MediaRef>nowhere</MediaRef>");
        project.read(&container("s1", &video, ""), false).unwrap();
        assert_eq!(project.timelines().unwrap()[0].unresolved, 1);
    }

    #[test]
    fn a_project_without_timelines_is_reported() {
        assert!(Project::default().timelines().is_err());
    }

    #[test]
    fn rewrites_cpp_style_tag_names_only() {
        assert_eq!(
            fix_tags("<a><X::Y b=\"c::d\">e::f</X::Y></a>"),
            "<a><X.Y b=\"c::d\">e::f</X.Y></a>"
        );
    }

    #[test]
    fn finds_loader_paths_inside_a_composition() {
        let text = r#"Clip { Filename = "E:\\GFX\\logo.png", }, Filename = """#;
        assert_eq!(lua_filenames(text), ["E:\\GFX\\logo.png"]);
    }
}
