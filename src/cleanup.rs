//! LOGIC DỌN DẸP CLIP (thuần Rust, không dính GPUI): tự tìm thư mục footage từ timeline, phát
//! hiện thư mục lồng nhau, chuẩn bị một lần quét, và đối chiếu file của từng thư mục với tập clip
//! đã dùng trên các timeline.
//!
//! Backend chỉ liệt kê file của một thư mục (`Backend::list_media`). Việc quyết định
//! "đã dùng hay chưa" nằm ở đây.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::backend::MoveOutcome;
use crate::engine::project::ProjectKind;
use crate::engine::scan::is_footage;
use crate::paths;
use crate::state::{
    AppState, FolderId, FolderMode, LogLine, MediaFile, MoveItem, MoveJob, MoveProgress,
    ScanFolder, ScanProgress, ScanRun, SkippedFolder, TimelineStatus, Tone, UnusedClip, UsedSet,
};

/// Tên thư mục chờ xóa, nằm ngay trong thư mục được quét. Ứng dụng KHÔNG xóa file, chỉ chuyển vào đây.
pub const HOLDING_DIR: &str = "Trash";

/// Tên thư mục chờ xóa của các bản trước. Chỉ dùng để bỏ qua khi quét, để file đã chuyển vào đó
/// không bị đề xuất lại.
const OLD_HOLDING_DIR: &str = "_ChuaSuDung";

/// Thư mục của người dùng mà chế độ Tự động không quét: chúng thường chứa lẫn nhiều thứ.
const SHARED_DIRS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "movies",
    "music",
    "pictures",
    "videos",
];

/// Tỷ lệ video/audio/ảnh "chưa dùng" vượt mức này thì cảnh báo người dùng kiểm tra đã nạp đủ
/// timeline chưa.
pub const UNUSED_WARN_RATIO: f64 = 0.5;

/// Các cặp (cha, con) trong danh sách: thư mục cha chứa thư mục con.
pub fn nested_pairs(folders: &[ScanFolder]) -> Vec<(FolderId, FolderId)> {
    let mut pairs = Vec::new();
    for parent in folders {
        for child in folders {
            if paths::is_ancestor(&parent.path, &child.path) {
                pairs.push((parent.id, child.id));
            }
        }
    }
    pairs
}

/// Các thư mục tham gia ít nhất một cặp lồng nhau (giao diện đánh dấu cảnh báo cho chúng).
pub fn nested_ids(folders: &[ScanFolder]) -> HashSet<FolderId> {
    nested_pairs(folders)
        .into_iter()
        .flat_map(|(parent, child)| [parent, child])
        .collect()
}

/// Tên này có phải thư mục chờ xóa (bản này hoặc bản trước) không?
pub fn is_holding_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case(HOLDING_DIR) || name.eq_ignore_ascii_case(OLD_HOLDING_DIR)
}

/// File video mà các timeline dùng trên track video, mỗi file một lần. Chế độ Tự động lấy thư
/// mục chứa chúng làm thư mục rà soát; audio, ảnh tĩnh không tính (nhạc, đồ họa thường nằm ở kho
/// dùng chung).
pub fn footage_files(state: &AppState) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    let sequences = state
        .timelines
        .iter()
        .flat_map(|timeline| timeline.included());
    for clip in sequences.flat_map(|sequence| &sequence.clips) {
        if is_footage(&clip.source) && seen.insert(paths::normalize(&clip.source)) {
            files.push(clip.source.clone());
        }
    }
    files
}

/// Vì sao chế độ Tự động không quét `dir` (`None` là quét được). Quét một thư mục quá rộng sẽ
/// đề xuất chuyển cả những file không liên quan tới dự án.
pub fn unsafe_reason(dir: &Path, home: Option<&Path>) -> Option<&'static str> {
    let text = paths::normalize(dir);
    let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| is_holding_dir(part)) {
        return Some("Nằm trong thư mục chờ xóa");
    }

    // Gốc ổ đĩa, ổ gắn ngoài (`/Volumes/SSD`, `/media/tên/SSD`) hoặc gốc ổ mạng.
    let drive_root = match parts.as_slice() {
        [] => true,
        [drive] => drive.ends_with(':') || *drive == "volumes" || *drive == "mnt",
        ["volumes" | "mnt" | "media", _] => true,
        ["media", _, _] => true,
        ["run", "media", _, _] => true,
        _ => text.starts_with("//") && parts.len() <= 2,
    };
    if drive_root {
        return Some("Là gốc ổ đĩa");
    }

    let home = paths::normalize(home?);
    if text == home {
        return Some("Là thư mục người dùng");
    }
    if home.starts_with(&format!("{text}/")) {
        return Some("Chứa thư mục người dùng");
    }
    let rest = text.strip_prefix(&home)?.strip_prefix('/')?;
    let shared = rest.strip_prefix("onedrive/").unwrap_or(rest);
    SHARED_DIRS
        .contains(&shared)
        .then_some("Là thư mục chung của máy")
}

/// Kết quả tính thư mục cho chế độ Tự động.
#[derive(Debug, Default)]
pub struct FolderPlan {
    /// Thư mục sẽ quét, kèm số file video timeline dùng nằm trong đó.
    pub folders: Vec<(PathBuf, usize)>,
    pub skipped: Vec<SkippedFolder>,
    /// File video không tìm thấy (đường dẫn ghi trong XML).
    pub missing: Vec<PathBuf>,
}

/// Từ nơi tìm thấy từng file video, tính ra danh sách thư mục sẽ quét.
///
/// `excluded` là các thư mục người dùng đã bỏ (đã chuẩn hóa). Khi quét cả thư mục con, thư mục
/// nằm trong một thư mục khác của danh sách được gộp vào thư mục ngoài.
pub fn plan_folders(
    located: &[(PathBuf, Option<PathBuf>)],
    recursive: bool,
    excluded: &HashSet<String>,
    home: Option<&Path>,
) -> FolderPlan {
    let mut plan = FolderPlan::default();
    // Khóa đã chuẩn hóa nên thư mục cha luôn đứng trước thư mục con.
    let mut dirs: BTreeMap<String, (PathBuf, usize)> = BTreeMap::new();
    for (original, found) in located {
        match found.as_deref().and_then(Path::parent) {
            Some(dir) => {
                dirs.entry(paths::normalize(dir))
                    .or_insert_with(|| (dir.to_path_buf(), 0))
                    .1 += 1;
            }
            None => plan.missing.push(original.clone()),
        }
    }

    for (key, (path, clips)) in dirs {
        if excluded.contains(&key) {
            continue;
        }
        if let Some(reason) = unsafe_reason(&path, home) {
            plan.skipped.push(SkippedFolder {
                path,
                clips,
                reason,
            });
            continue;
        }
        let outer = plan
            .folders
            .iter_mut()
            .find(|(outer, _)| recursive && paths::is_ancestor(outer, &path));
        match outer {
            Some((_, total)) => *total += clips,
            None => plan.folders.push((path, clips)),
        }
    }
    plan
}

/// Lý do chưa thể quét (nếu có).
pub fn blocker(state: &AppState) -> Option<&'static str> {
    // Quét khi còn file đang đọc thì clip của file đó sẽ bị coi nhầm là chưa dùng.
    if state.is_reading() {
        return Some("Đang đọc timeline, vui lòng đợi");
    }
    if state.summary().valid == 0 {
        if unread_projects(state) > 0 {
            return Some("Dự án CapCut/Premiere chưa đọc được nội dung (chờ đặc tả)");
        }
        return Some("Chưa có timeline hợp lệ để đối chiếu");
    }
    match state.folder_mode {
        FolderMode::Manual if state.folders.is_empty() => Some("Chưa chọn thư mục nào để rà soát"),
        FolderMode::Auto if state.auto.busy.is_some() => Some("Đang tìm file footage…"),
        // Còn file thiếu thì vẫn bấm quét được: hộp thoại chọn lại sẽ mở ra.
        FolderMode::Auto if state.auto.folders.is_empty() && state.auto.missing.is_empty() => {
            Some("Chưa tìm được thư mục footage nào để quét")
        }
        _ => None,
    }
}

/// Số file chỉ được dùng ở các timeline chưa chọn: trang Dọn dẹp sẽ coi chúng là chưa dùng.
pub fn only_in_excluded(state: &AppState) -> usize {
    if state.excluded_sequences() == 0 {
        return 0;
    }
    let used = used_set(state);
    let mut seen = HashSet::new();
    state
        .timelines
        .iter()
        .flat_map(|timeline| &timeline.sequences)
        .filter(|sequence| !sequence.included)
        .flat_map(|sequence| {
            let clips = sequence.clips.iter().map(|clip| &clip.source);
            clips.chain(&sequence.referenced)
        })
        .filter(|path| !used.contains(path) && seen.insert(paths::normalize(path)))
        .count()
}

/// Tập mọi file mà các timeline đang tính sử dụng: clip trên track video, mọi file khác được khai
/// báo trong timeline (audio, timeline lồng...), và chính các file đã nạp (không bao giờ bị chuyển).
pub fn used_set(state: &AppState) -> UsedSet {
    let mut used = UsedSet::default();
    for timeline in &state.timelines {
        used.insert(&timeline.path);
        for sequence in timeline.included() {
            for clip in &sequence.clips {
                used.insert(&clip.source);
            }
            for file in &sequence.referenced {
                used.insert(file);
            }
        }
    }
    used
}

/// Chuẩn bị một lần quét: xếp các thư mục vào hàng đợi liệt kê.
///
/// Khi các thư mục lồng nhau, thư mục ngoài cùng được liệt kê trước nên "sở hữu" file, và mỗi
/// file chỉ được tính một lần. Giao diện vẫn cảnh báo người dùng về việc lồng nhau.
pub fn prepare(state: &AppState, id: u64) -> Result<ScanProgress, &'static str> {
    if let Some(reason) = blocker(state) {
        return Err(reason);
    }

    let mut order: Vec<&ScanFolder> = state.scan_folders().iter().collect();
    if order.is_empty() {
        return Err("Chưa tìm được thư mục footage nào để quét");
    }
    order.sort_by_key(|folder| paths::normalize(&folder.path).len());

    // Chế độ Tùy chọn luôn quét cả thư mục con. Thư mục người dùng đã bỏ ở chế độ Tự động thì
    // không được quét kể cả khi nằm trong một thư mục khác.
    let auto = state.folder_mode == FolderMode::Auto;

    Ok(ScanProgress {
        id,
        announce: false,
        recursive: !auto || state.auto.recursive,
        skip: if auto {
            state.auto.excluded.iter().cloned().collect()
        } else {
            Vec::new()
        },
        pending: order
            .iter()
            .map(|folder| (folder.id, folder.path.clone()))
            .collect(),
        folders: order.len(),
        total: 0,
        done: 0,
        used_count: 0,
        media_total: 0,
        unused: Vec::new(),
        folder_files: Vec::new(),
        seen: HashSet::new(),
        used_set: Box::new(used_set(state)),
    })
}

/// Đối chiếu các file của một thư mục vừa liệt kê xong.
pub fn collect(progress: &mut ScanProgress, folder: FolderId, files: Vec<MediaFile>) {
    let mut count = 0usize;
    for mut file in files {
        if !progress.seen.insert(paths::normalize(&file.path)) {
            continue;
        }
        count += 1;
        progress.media_total += usize::from(file.media);
        if progress.used_set.contains(&file.path) {
            progress.used_count += 1;
        } else {
            // File đi kèm mà timeline đang dùng (hoặc là một timeline đã nạp) thì ở lại.
            let used = &progress.used_set;
            file.sidecars
                .retain(|sidecar| !used.contains(&file.path.with_file_name(&sidecar.name)));
            progress.unused.push(UnusedClip::from_file(folder, file));
        }
    }
    progress.total += count;
    progress.done += count;
    progress.folder_files.push((folder, count));
}

/// Lý do chưa thể di chuyển (nếu có).
pub fn move_blocker(state: &AppState) -> Option<&'static str> {
    if state.move_run.is_running() {
        return Some("Đang di chuyển file");
    }
    // Chưa đọc được dự án thì mọi file của nó đều trông như chưa dùng: không cho chuyển.
    if unread_projects(state) > 0 {
        return Some("Còn dự án chưa đọc được: chưa cho di chuyển");
    }
    // Đã bấm quét lại: danh sách cũ sắp được thay, chưa cho chuyển.
    if state.auto.scan_after {
        return Some("Đang tìm file footage…");
    }
    match &state.scan {
        ScanRun::Finished(report) if report.cancelled => Some("Lần quét đã bị hủy, hãy quét lại"),
        ScanRun::Finished(_) if state.review.selected_count() == 0 => {
            Some("Chưa chọn clip nào để di chuyển")
        }
        ScanRun::Finished(_) => None,
        ScanRun::Running(_) => Some("Đang quét…"),
        ScanRun::Idle => Some("Chưa có kết quả quét"),
    }
}

/// Số file timeline không đọc được: clip của chúng có thể bị coi nhầm là chưa dùng.
pub fn unreadable_timelines(state: &AppState) -> usize {
    state
        .timelines
        .iter()
        .filter(|entry| matches!(entry.status, TimelineStatus::Warning { .. }))
        .filter(|entry| entry.kind != ProjectKind::Other)
        .count()
}

/// Số dự án đã nhận diện nhưng chưa đọc được nội dung (chờ đặc tả).
pub fn unread_projects(state: &AppState) -> usize {
    state
        .timelines
        .iter()
        .filter(|entry| entry.status == TimelineStatus::Unread)
        .count()
}

/// Dựng danh sách việc di chuyển từ các clip đang chọn.
///
/// Mỗi clip (cùng các file đi kèm) đi vào `<thư mục rà soát>/Trash/<đường dẫn con ban đầu>`,
/// nên cấu trúc thư mục con được giữ nguyên.
pub fn prepare_move(state: &AppState) -> Result<MoveProgress, &'static str> {
    if let Some(reason) = move_blocker(state) {
        return Err(reason);
    }
    let ScanRun::Finished(report) = &state.scan else {
        return Err("Hãy quét thư mục trước");
    };

    let mut jobs = VecDeque::new();
    for (index, clip) in report.unused.iter().enumerate() {
        if !state.review.is_selected(index) {
            continue;
        }
        let Some(folder) = state
            .scan_folders()
            .iter()
            .find(|folder| folder.id == clip.folder)
        else {
            continue;
        };

        let holding = folder.path.join(HOLDING_DIR);
        let relative_dir = clip
            .path
            .parent()
            .and_then(|dir| dir.strip_prefix(&folder.path).ok())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let target_dir = holding.join(relative_dir);

        let mut items = vec![MoveItem {
            from: clip.path.clone(),
            to: target_dir.join(&clip.name),
        }];
        for sidecar in &clip.sidecars {
            items.push(MoveItem {
                from: clip.path.with_file_name(&sidecar.name),
                to: target_dir.join(&sidecar.name),
            });
        }

        jobs.push_back(MoveJob {
            index,
            name: clip.name.clone(),
            items,
            size_mb: clip.total_mb(),
            holding,
        });
    }

    if jobs.is_empty() {
        return Err("Chưa chọn clip nào để di chuyển");
    }
    Ok(MoveProgress::new(jobs))
}

/// Ghi nhận kết quả chuyển một clip.
pub fn apply_move(progress: &mut MoveProgress, job: &MoveJob, outcome: MoveOutcome) {
    match outcome {
        MoveOutcome::Moved => progress.note_moved(job),
        MoveOutcome::Failed(reason) => {
            progress.failed += 1;
            progress.log.push(LogLine::new(
                Tone::Danger,
                format!("Không chuyển được {}: {reason}", job.name),
            ));
        }
    }
    progress.done += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_refuses_folders_that_are_too_broad() {
        let home = Path::new("C:/Users/me");
        for dir in [
            "D:/",
            "C:\\Users\\me",
            "C:/Users",
            "C:/Users/me/Downloads",
            "C:/Users/me/OneDrive/Desktop",
            "C:/Users/me/Videos",
            "/",
            "/Volumes/SSD",
            "/media/me/SSD",
            "//nas/footage",
            "D:/Project/Trash/day1",
            "D:/Project/_ChuaSuDung",
        ] {
            assert!(unsafe_reason(Path::new(dir), Some(home)).is_some(), "{dir}");
        }
        for dir in [
            "D:/Footage",
            "C:/Users/me/Videos/Tet 2026",
            "C:/Users/me/Downloads/Job/clips",
            "/Volumes/SSD/Project",
            "//nas/footage/day1",
        ] {
            assert_eq!(unsafe_reason(Path::new(dir), Some(home)), None, "{dir}");
        }
    }

    #[test]
    fn folders_come_from_where_the_footage_was_found() {
        let found = |path: &str| (PathBuf::from(path), Some(PathBuf::from(path)));
        let mut located = vec![
            found("D:/P/day1/a.mp4"),
            found("D:/P/day1/b.mp4"),
            found("D:/P/day1/retake/c.mp4"),
            found("D:/P/day2/d.mp4"),
            found("D:/e.mp4"),
        ];
        located.push((PathBuf::from("D:/gone/f.mp4"), None));

        let flat = plan_folders(&located, false, &HashSet::new(), None);
        let folders: Vec<(&str, usize)> = flat
            .folders
            .iter()
            .map(|(path, clips)| (path.to_str().unwrap(), *clips))
            .collect();
        assert_eq!(
            folders,
            [("D:/P/day1", 2), ("D:/P/day1/retake", 1), ("D:/P/day2", 1)]
        );
        assert_eq!(flat.skipped.len(), 1);
        assert_eq!(flat.missing, [PathBuf::from("D:/gone/f.mp4")]);

        let excluded = HashSet::from([paths::normalize(Path::new("D:/P/day2"))]);
        let deep = plan_folders(&located, true, &excluded, None);
        assert_eq!(deep.folders, [(PathBuf::from("D:/P/day1"), 3)]);
    }
}
