//! BỘ ĐIỀU KHIỂN: nhận `UiEvent`, cập nhật `AppState`, trả về việc nặng cần chạy nền (`Effect`).
//!
//! Rust thuần (không dính GPUI) nên viết test trực tiếp được cho module này.
//!
//! Việc nặng chạy theo từng bước một: mỗi lúc một file `.llc`, một thư mục, hoặc một clip; kết
//! quả quay về dưới dạng `UiEvent` rồi `Controller` giao bước kế tiếp. Timeline thì được đọc
//! song song vì chúng độc lập với nhau.
//!
//! Chế độ Tự động của trang Dọn dẹp: mỗi khi danh sách timeline đổi (và đã đọc xong), kiểm tra
//! các file video ở luồng nền rồi tính thư mục rà soát từ nơi tìm thấy chúng.
//!
//! Theo thời gian thực: đầu vào đổi thì trang Dọn dẹp tự quét lại (xem `rescan_if_due`), file
//! timeline được ghi lại thì tự đọc lại, và quay lại cửa sổ thì quét ngầm để bắt thay đổi trên
//! đĩa. Nút bấm chỉ dành cho việc thực hiện (chuyển đổi, di chuyển file).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::backend::{Backend, ExportOutcome, MoveOutcome, TimelineInspection};
use crate::cleanup;
use crate::effects::{Effect, Watched};
use crate::engine::project::{self, CAPCUT_CONTENT, CAPCUT_META};
use crate::events::UiEvent;
use crate::paths;
use crate::plan::{self, format_size};
use crate::state::{
    AppState, AutoTask, CleanupView, ConvertRun, ConvertSettings, ConvertView, ExportJob,
    ExtendEdge, FileStamp, FilterKind, FolderId, FolderMode, LogLine, MediaFile, MoveJob,
    MoveProgress, MoveRun, Page, RunProgress, ScanFolder, ScanProgress, ScanRun, SequenceFacts,
    StatusMessage, TimelineEntry, TimelineId, TimelineStatus, Tone, UnusedClip, EXTEND_SPEC,
};

const BUSY_MOVING: &str = "Đang di chuyển file: đợi xong hoặc bấm Hủy trước khi đổi timeline";
const LAST_SEQUENCE: &str =
    "Cần giữ ít nhất một timeline; muốn bỏ cả file thì xóa nó khỏi danh sách";
const BUSY_MOVING_FOLDERS: &str = "Đang di chuyển file: đợi xong rồi hãy đổi danh sách thư mục";
const NO_FOOTAGE_FOLDER: &str = "Chưa tìm được thư mục footage nào để quét";

pub struct Controller {
    backend: Arc<dyn Backend>,
}

impl Controller {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self { backend }
    }

    pub fn is_mock(&self) -> bool {
        self.backend.is_mock()
    }

    /// Xử lý một sự kiện và trả về những việc nặng cần chạy ở luồng nền.
    pub fn handle(&self, state: &mut AppState, event: UiEvent) -> Vec<Effect> {
        let refresh_plan = affects_plan(&event);
        let refresh_preview = refresh_plan || matches!(event, UiEvent::SetPreviewFilter(_));
        let settings_before = state.convert.clone();
        let mut effects = Vec::new();

        match event {
            UiEvent::SelectPage(page) => state.page = page,

            // Các sự kiện `Pick…` cần hộp thoại của hệ điều hành nên do `AppRoot` đổi thành
            // `DropPaths` / `SetOutputDir` / `AddScanFolders` / `RelinkFolders` trước khi tới
            // đây (xem app.rs).
            UiEvent::PickTimelines
            | UiEvent::PickOutputDir
            | UiEvent::PickScanFolder
            | UiEvent::PickRelinkFolder => {}
            UiEvent::DialogFailed(reason) => {
                state.status = StatusMessage::new(
                    Tone::Warning,
                    format!("Không mở được hộp thoại chọn file: {reason}"),
                );
            }

            UiEvent::DropPaths(paths) => self.handle_drop(state, paths, &mut effects),
            UiEvent::RemoveTimeline(id) => remove_timeline(state, id),
            UiEvent::ClearTimelines => clear_timelines(state),
            UiEvent::ToggleSequence(id, index) => toggle_sequence(state, id, index),
            UiEvent::TimelineInspected(id, inspection, stamp) => {
                apply_inspection(state, id, inspection, stamp)
            }
            UiEvent::Refresh => refresh(state, &mut effects),
            UiEvent::FilesChangedOnDisk(changed) => reload_changed(state, changed, &mut effects),
            UiEvent::MediaChecked(sizes) => media_checked(state, sizes),

            UiEvent::SetExtend(edge, seconds) => {
                let value = EXTEND_SPEC.clamp(seconds);
                match edge {
                    ExtendEdge::In => state.convert.extend_in = value,
                    ExtendEdge::Out => state.convert.extend_out = value,
                }
            }
            UiEvent::SetFilterEnabled(kind, enabled) => {
                state.convert.filter_mut(kind).enabled = enabled;
                state.status = filters_status(&state.convert);
            }
            UiEvent::SetFilterValue(kind, value) => {
                if let Some(spec) = kind.spec() {
                    state.convert.filter_mut(kind).value = spec.clamp(value);
                }
            }
            UiEvent::DisableAllFilters => {
                for kind in FilterKind::ALL {
                    state.convert.filter_mut(kind).enabled = false;
                }
                state.status = filters_status(&state.convert);
            }
            UiEvent::SetSaveNextToSource(enabled) => {
                state.convert.save_next_to_source = enabled;
                state.status = output_status(&state.convert);
            }
            UiEvent::SetOutputDir(dir) => {
                state.convert.fallback_dir = dir;
                state.status = output_status(&state.convert);
            }

            UiEvent::SetConvertView(view) => state.convert_view = view,
            UiEvent::SetPreviewFilter(filter) => state.preview_filter = filter,
            UiEvent::StartConvert => effects.extend(start_convert(state)),
            UiEvent::LlcExported(job, outcome) => {
                effects.extend(llc_exported(state, &job, outcome))
            }
            UiEvent::CancelConvert => cancel_convert(state),
            UiEvent::OpenOutputDir(dir) | UiEvent::OpenHoldingDir(dir) => {
                effects.extend(self.open_folder(state, dir))
            }

            UiEvent::SetCleanupView(view) => {
                state.cleanup_view = view;
                state.review.confirming = false;
            }
            UiEvent::SetFolderMode(mode) => set_folder_mode(state, mode),
            UiEvent::SetScanSubfolders(recursive) => set_scan_subfolders(state, recursive),
            UiEvent::ExcludeAutoFolder(id) => exclude_auto_folder(state, id),
            UiEvent::RestoreAutoFolders => restore_auto_folders(state),
            UiEvent::FilesLocated { request, located } => {
                effects.extend(files_located(state, request, located))
            }
            UiEvent::OpenRelink => open_relink(state),
            UiEvent::RelinkFolders(roots) => effects.extend(relink_folders(state, roots)),
            UiEvent::FilesFound { request, found } => files_found(state, request, found),
            UiEvent::SkipMissing => effects.extend(skip_missing(state)),
            UiEvent::CancelRelink => cancel_relink(state),
            UiEvent::AddScanFolders(paths) => add_scan_folders(state, paths),
            UiEvent::RemoveScanFolder(id) => remove_scan_folder(state, id),
            UiEvent::ClearScanFolders => clear_scan_folders(state),
            UiEvent::StartScan => effects.extend(self.start_scan(state)),
            UiEvent::FolderListed {
                scan,
                folder,
                files,
            } => effects.extend(folder_listed(state, scan, folder, files)),
            UiEvent::CancelScan => cancel_scan(state),

            UiEvent::SetReviewQuery(query) => {
                state.review.query = query;
                refresh_review(state);
            }
            UiEvent::SetReviewFilter(filter) => {
                state.review.filter = filter;
                refresh_review(state);
            }
            UiEvent::ToggleUnused(index, selected) => toggle_unused(state, index, selected),
            UiEvent::SelectVisible(selected) => select_visible(state, selected),
            UiEvent::RequestMove => request_move(state),
            UiEvent::CancelConfirmMove => state.review.confirming = false,
            UiEvent::ConfirmMove => effects.extend(confirm_move(state)),
            UiEvent::ClipMoved(job, outcome) => effects.extend(clip_moved(state, &job, outcome)),
            UiEvent::CancelMove => cancel_move(state),

            UiEvent::DismissToast(id) => state.toasts.retain(|toast| toast.id != id),
            UiEvent::ToastTick => {
                for toast in &mut state.toasts {
                    toast.ticks_left = toast.ticks_left.saturating_sub(1);
                }
                state.toasts.retain(|toast| toast.ticks_left > 0);
            }
        }

        // Đổi cấu hình sau khi chuyển đổi: file .llc trên đĩa không còn khớp.
        if state.convert != settings_before {
            state.convert_outdated = true;
        }

        // Chế độ Tự động tìm lại file footage khi danh sách timeline vừa đổi.
        effects.extend(locate_if_stale(state));
        effects.extend(self.rescan_if_due(state));

        // Kế hoạch xuất .llc chỉ tính lại khi timeline hoặc cấu hình đổi, không tính ở mỗi lần vẽ.
        if refresh_plan {
            state.plan = plan::build(state);
        }
        if refresh_preview {
            state.preview_visible = plan::visible_indices(&state.plan, state.preview_filter);
        }
        effects
    }

    /// Xử lý file/thư mục được thả vào cửa sổ. Ở trang Dọn dẹp clip, thư mục được thêm làm thư
    /// mục rà soát còn file vẫn được nạp làm timeline; ở trang khác, mọi thứ coi là timeline.
    /// Thư mục dự án CapCut thì trả về `draft_content.json` trong đó: đấy là dự án, không phải
    /// thư mục footage để quét (quét nó có thể đề xuất chuyển file nội bộ của CapCut).
    fn capcut_project_in(&self, path: &Path) -> Option<PathBuf> {
        if !self.backend.is_directory(path) {
            return None;
        }
        [CAPCUT_CONTENT, CAPCUT_META]
            .iter()
            .any(|name| self.backend.file_exists(&path.join(name)))
            .then(|| path.join(CAPCUT_CONTENT))
    }

    fn handle_drop(&self, state: &mut AppState, paths: Vec<PathBuf>, effects: &mut Vec<Effect>) {
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .map(|path| self.capcut_project_in(&path).unwrap_or(path))
            .collect();
        if state.page != Page::Cleanup {
            add_timelines(state, paths, effects);
            return;
        }

        let (dirs, files): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|path| self.backend.is_directory(path));
        if !files.is_empty() {
            add_timelines(state, files, effects);
        }
        if dirs.is_empty() {
            return;
        }
        // Đang hỏi chọn lại file thiếu thì thư mục thả vào là nơi để tìm.
        if state.auto.relinking {
            effects.extend(relink_folders(state, dirs));
        } else {
            add_scan_folders(state, dirs);
        }
    }

    /// Bắt đầu quét: liệt kê lần lượt từng thư mục ở luồng nền. Chế độ Tự động kiểm tra lại các
    /// file footage trước, vì ổ đĩa có thể vừa rút hoặc vừa cắm.
    fn start_scan(&self, state: &mut AppState) -> Option<Effect> {
        if state.scan.is_running() || state.move_run.is_running() {
            return None;
        }
        if let Some(reason) = cleanup::blocker(state) {
            state.status = StatusMessage::new(Tone::Warning, reason);
            return None;
        }
        if state.folder_mode == FolderMode::Auto {
            state.auto.stale = true;
            state.auto.scan_after = true;
            state.auto.relinking = false;
            state.cleanup_view = CleanupView::Folders;
            state.status = StatusMessage::new(Tone::Info, "Đang tìm file footage…");
            return None;
        }
        if let Some(reason) = self.missing_folder(state) {
            state.status = StatusMessage::new(Tone::Warning, reason);
            return None;
        }

        begin_scan(state, true)
    }

    /// Thư mục tự thêm đã rút ổ đĩa thì phải báo, nếu không kết quả "0 file chưa dùng" sẽ gây
    /// hiểu lầm.
    fn missing_folder(&self, state: &AppState) -> Option<String> {
        if state.folder_mode != FolderMode::Manual {
            return None;
        }
        let missing = state
            .folders
            .iter()
            .find(|folder| !self.backend.is_directory(&folder.path))?;
        Some(format!(
            "Không tìm thấy thư mục “{}”: cắm lại ổ đĩa hoặc bỏ nó khỏi danh sách",
            missing.path.display()
        ))
    }

    /// Theo thời gian thực: quét lại ngay khi đầu vào của lần quét đổi, không cần bấm nút. Chỉ
    /// làm khi trang Dọn dẹp đang mở và không vướng việc khác.
    fn rescan_if_due(&self, state: &mut AppState) -> Option<Effect> {
        if !(state.scan_stale || state.refresh_due)
            || state.page != Page::Cleanup
            || state.is_reading()
            || state.move_run.is_running()
            || state.scan.is_running()
            || state.background_scan.is_some()
        {
            return None;
        }
        // Chế độ Tự động: đợi tìm xong file footage.
        let auto = &state.auto;
        if state.folder_mode == FolderMode::Auto
            && (auto.stale || auto.busy.is_some() || auto.relinking || auto.scan_after)
        {
            return None;
        }
        state.scan_stale = false;
        state.refresh_due = false;
        // Chưa quét được thì thanh dưới cùng nói rõ lý do.
        if cleanup::blocker(state).is_some() || state.scan_folders().is_empty() {
            return None;
        }
        if let Some(reason) = self.missing_folder(state) {
            state.status = StatusMessage::new(Tone::Warning, reason);
            return None;
        }
        match &state.scan {
            ScanRun::Idle => begin_scan(state, false),
            ScanRun::Finished(report) if !report.cancelled && !state.review.confirming => {
                begin_background_scan(state)
            }
            // Người dùng đã hủy hoặc đang xác nhận di chuyển: để nguyên.
            _ => None,
        }
    }

    fn open_folder(&self, state: &mut AppState, dir: PathBuf) -> Option<Effect> {
        if !self.backend.is_directory(&dir) {
            state.status = StatusMessage::new(
                Tone::Warning,
                format!("Không tìm thấy thư mục {}", dir.display()),
            );
            return None;
        }
        state.status = StatusMessage::new(Tone::Info, format!("Mở thư mục {}", dir.display()));
        Some(Effect::OpenFolder(dir))
    }
}

/// Sự kiện nào làm đổi kết quả của `plan::build`.
fn affects_plan(event: &UiEvent) -> bool {
    matches!(
        event,
        UiEvent::DropPaths(_)
            | UiEvent::RemoveTimeline(_)
            | UiEvent::ClearTimelines
            | UiEvent::ToggleSequence(..)
            | UiEvent::TimelineInspected(..)
            | UiEvent::FilesChangedOnDisk(..)
            | UiEvent::MediaChecked(..)
            | UiEvent::SetExtend(..)
            | UiEvent::SetFilterEnabled(..)
            | UiEvent::SetFilterValue(..)
            | UiEvent::DisableAllFilters
            | UiEvent::SetSaveNextToSource(_)
            | UiEvent::SetOutputDir(_)
    )
}

// ---------------------------------------------------------------------------
// Nạp timeline
// ---------------------------------------------------------------------------

/// Thêm các file vào danh sách ở trạng thái "Đang đọc…" rồi giao việc đọc cho luồng nền.
fn add_timelines(state: &mut AppState, paths: Vec<PathBuf>, effects: &mut Vec<Effect>) {
    if paths.is_empty() {
        return;
    }
    // Clip đang chờ chuyển có thể nằm trong timeline mới, nên không nhận thêm giữa chừng.
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING);
        return;
    }

    let mut added = Vec::new();
    let mut skipped = 0usize;
    let mut batch = HashSet::new();

    for path in paths {
        // Dự án CapCut gồm hai file cùng thư mục: nạp file nào cũng quy về `draft_content.json`,
        // và thả cả hai cùng lúc chỉ là một dự án.
        let path = project::capcut_content(&path).unwrap_or(path);
        if !batch.insert(paths::normalize(&path)) {
            continue;
        }
        if state.has_path(&path) {
            skipped += 1;
            continue;
        }
        let id = state.next_timeline_id();
        state.timelines.push(TimelineEntry::new(
            id,
            path.clone(),
            TimelineStatus::Reading,
        ));
        added.push(id);
        effects.push(Effect::InspectTimeline { id, path });
    }

    if added.is_empty() {
        state.status = summarize_import(0, skipped, 0);
        return;
    }

    timelines_changed(state);
    state.import_batch.ids.extend(added);
    state.import_batch.skipped += skipped;
    state.status = StatusMessage::new(
        Tone::Info,
        format!("Đang đọc {} file…", state.import_batch.ids.len()),
    );
}

fn apply_inspection(
    state: &mut AppState,
    id: TimelineId,
    inspection: TimelineInspection,
    stamp: Option<FileStamp>,
) {
    // Không nằm trong đợt đang nạp nghĩa là đọc lại vì file được ghi lại.
    let reload = !state.import_batch.ids.contains(&id);
    let mut notice = None;
    // Không tìm thấy nghĩa là người dùng đã xóa file khỏi danh sách trong lúc đang đọc.
    if let Some(entry) = state.timelines.iter_mut().find(|entry| entry.id == id) {
        entry.stamp = stamp;
        entry.parts.clear();
        match inspection {
            TimelineInspection::Recognized { parts } => {
                let missing = parts
                    .iter()
                    .any(|part| !part.found && part.name == CAPCUT_CONTENT);
                entry.parts = parts;
                entry.sequences.clear();
                entry.status = if missing {
                    TimelineStatus::Warning {
                        reason: format!("Thiếu {CAPCUT_CONTENT} trong thư mục dự án"),
                    }
                } else {
                    TimelineStatus::Unread
                };
            }
            TimelineInspection::Valid { mut sequences } => {
                if entry.chosen_by_user {
                    keep_selection(&entry.sequences, &mut sequences);
                }
                entry.sequences = sequences;
                entry.status = TimelineStatus::Valid {
                    clip_count: entry.clip_count(),
                };
                if reload {
                    notice = Some((Tone::Success, format!("Đã đọc lại “{}”", entry.file_name)));
                }
            }
            // Bản mới không đọc được thì giữ bản cũ: bỏ nó đi là clip của timeline này bị coi là
            // chưa dùng.
            TimelineInspection::Invalid { reason } if !entry.sequences.is_empty() => {
                entry.status = TimelineStatus::Valid {
                    clip_count: entry.clip_count(),
                };
                notice = Some((
                    Tone::Warning,
                    format!(
                        "Không đọc được bản mới của “{}” ({reason}): đang dùng bản đã đọc trước",
                        entry.file_name
                    ),
                ));
            }
            TimelineInspection::Invalid { reason } => {
                entry.status = TimelineStatus::Warning { reason };
            }
        }
        state.auto.stale = true;
        state.convert_outdated = true;
    }

    finish_import(state);
    // Số liệu tự đổi thì phải nói vì sao.
    if let Some((tone, text)) = notice {
        state.push_toast(tone, text.clone());
        state.status = StatusMessage::new(tone, text);
    }
}

/// Giữ lựa chọn timeline của người dùng khi đọc lại file; không còn timeline nào đã chọn thì dùng
/// mặc định của bộ đọc.
fn keep_selection(previous: &[SequenceFacts], sequences: &mut [SequenceFacts]) {
    let chosen: HashSet<&str> = previous
        .iter()
        .filter(|sequence| sequence.included)
        .map(|sequence| sequence.name.as_str())
        .collect();
    if sequences.iter().any(|s| chosen.contains(s.name.as_str())) {
        for sequence in sequences {
            sequence.included = chosen.contains(sequence.name.as_str());
        }
    }
}

/// Các file timeline cần theo dõi (đang đọc thì đợi đọc xong).
pub fn watch_list(state: &AppState) -> Vec<Watched> {
    state
        .timelines
        .iter()
        .filter(|entry| entry.status != TimelineStatus::Reading)
        .map(|entry| (entry.id, entry.path.clone(), entry.stamp))
        .collect()
}

/// File timeline được ghi lại (ví dụ xuất lại từ phần mềm dựng): đọc lại khi thấy cùng một dấu mới hai
/// lần liên tiếp, để không đọc file đang ghi dở.
fn reload_changed(
    state: &mut AppState,
    changed: Vec<(TimelineId, FileStamp)>,
    effects: &mut Vec<Effect>,
) {
    // Đang chuyển file thì để nhịp sau.
    if state.move_run.is_running() {
        return;
    }
    let mut reloading = Vec::new();
    for (id, stamp) in changed {
        let Some(entry) = state.timelines.iter_mut().find(|entry| entry.id == id) else {
            continue;
        };
        if entry.status == TimelineStatus::Reading || entry.stamp == Some(stamp) {
            continue;
        }
        if entry.changed != Some(stamp) {
            entry.changed = Some(stamp);
            continue;
        }
        entry.changed = None;
        entry.status = TimelineStatus::Reading;
        reloading.push(entry.file_name.clone());
        effects.push(Effect::InspectTimeline {
            id,
            path: entry.path.clone(),
        });
    }
    if !reloading.is_empty() {
        timelines_changed(state);
        state.status = StatusMessage::new(
            Tone::Info,
            format!(
                "“{}” vừa được ghi lại: đang đọc lại…",
                reloading.join("”, “")
            ),
        );
    }
}

/// Quay lại cửa sổ: file timeline, file media, ổ đĩa và thư mục footage có thể đã đổi.
fn refresh(state: &mut AppState, effects: &mut Vec<Effect>) {
    if state.timelines.is_empty() {
        return;
    }
    let watched = watch_list(state);
    if !watched.is_empty() {
        effects.push(Effect::CheckTimelines(watched));
    }
    let mut seen = HashSet::new();
    let media: Vec<PathBuf> = state
        .timelines
        .iter()
        .flat_map(|entry| &entry.sequences)
        .flat_map(|sequence| &sequence.clips)
        .map(|clip| &clip.source)
        .filter(|path| path.is_absolute() && seen.insert(paths::normalize(path)))
        .cloned()
        .collect();
    if !media.is_empty() {
        effects.push(Effect::CheckMedia(media));
    }
    if state.folder_mode == FolderMode::Auto && !state.auto.relinking {
        state.auto.stale = true;
    }
    state.refresh_due = true;
}

/// Cập nhật file media còn đó không (cắm lại ổ đĩa, chép thêm file...).
fn media_checked(state: &mut AppState, sizes: Vec<(PathBuf, Option<f64>)>) {
    let sizes: HashMap<String, Option<f64>> = sizes
        .into_iter()
        .map(|(path, size)| (paths::normalize(&path), size))
        .collect();
    let clips = state
        .timelines
        .iter_mut()
        .flat_map(|entry| &mut entry.sequences)
        .flat_map(|sequence| &mut sequence.clips);
    for clip in clips {
        if let Some(size) = sizes.get(&paths::normalize(&clip.source)) {
            let (found, size_mb) = (size.is_some(), size.unwrap_or(0.0));
            if clip.source_found != found || clip.size_mb != size_mb {
                clip.source_found = found;
                clip.size_mb = size_mb;
                state.convert_outdated = true;
            }
        }
    }
}

/// Đọc xong hết đợt nạp thì tổng kết một lần.
fn finish_import(state: &mut AppState) {
    if state.is_reading() {
        return;
    }
    let batch = std::mem::take(&mut state.import_batch);
    let loaded: Vec<&TimelineEntry> = state
        .timelines
        .iter()
        .filter(|entry| batch.ids.contains(&entry.id))
        .collect();
    if loaded.is_empty() {
        return;
    }
    let warnings = loaded
        .iter()
        .filter(|entry| matches!(entry.status, TimelineStatus::Warning { .. }))
        .count();
    // Dự án nhiều timeline chỉ tính một cái: nói rõ cái nào.
    let projects: Vec<String> = loaded
        .iter()
        .filter(|entry| entry.sequences.len() > 1)
        .map(|entry| {
            let chosen: Vec<&str> = entry.included().map(|s| s.name.as_str()).collect();
            format!(
                "“{}” có {} timeline, đang tính “{}”. Chọn thêm ở cột trái nếu cần.",
                entry.file_name,
                entry.sequences.len(),
                chosen.join("”, “")
            )
        })
        .collect();
    let status = summarize_import(loaded.len(), batch.skipped, warnings);
    for text in projects {
        state.push_toast(Tone::Info, text);
    }
    state.status = status;
}

// ---------------------------------------------------------------------------
// Chuyển đổi sang .llc
// ---------------------------------------------------------------------------

fn start_convert(state: &mut AppState) -> Option<Effect> {
    if state.run.is_running() {
        return None;
    }

    match plan::prepare(state) {
        Err(reason) => {
            state.status = StatusMessage::new(Tone::Warning, reason);
            None
        }
        Ok(prepared) => {
            let total = prepared.jobs.len();
            let mut progress = RunProgress::new(
                prepared.jobs,
                prepared.skipped,
                prepared.warnings,
                prepared.log,
            );
            state.convert_view = ConvertView::Result;
            state.convert_outdated = false;
            state.status =
                StatusMessage::new(Tone::Info, format!("Đang tạo 0/{total} file .llc…"));

            match progress.queue.pop_front() {
                Some(job) => {
                    state.run = ConvertRun::Running(progress);
                    Some(Effect::ExportLlc(job))
                }
                None => {
                    finish_convert(state, progress, false);
                    None
                }
            }
        }
    }
}

/// Ghi nhận một file đã ghi xong và giao file kế tiếp.
fn llc_exported(state: &mut AppState, job: &ExportJob, outcome: ExportOutcome) -> Option<Effect> {
    let ConvertRun::Running(progress) = &mut state.run else {
        return None;
    };

    let mut file = job
        .output
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| job.clip_name.clone());
    // File tách vào thư mục con: nhật ký ghi kèm tên thư mục con, còn "Mở thư mục" vẫn mở thư
    // mục xuất chung.
    let mut reported = job.output.as_path();
    if let Some(subfolder) = &job.subfolder {
        file = format!("{subfolder}/{file}");
        reported = job.output.parent().unwrap_or(reported);
    }

    match outcome {
        ExportOutcome::Created => {
            progress.created += 1;
            progress.note_output(reported);
            progress
                .log
                .push(LogLine::new(Tone::Success, format!("Đã tạo {file}")));
        }
        ExportOutcome::Overwrote => {
            progress.created += 1;
            progress.warnings += 1;
            progress.note_output(reported);
            progress.log.push(LogLine::new(
                Tone::Warning,
                format!("Đã ghi đè {file} (đã có file .llc cũ)"),
            ));
        }
        ExportOutcome::Failed(reason) => {
            progress.warnings += 1;
            progress.log.push(LogLine::new(
                Tone::Danger,
                format!("Không tạo được {file}: {reason}"),
            ));
        }
    }
    progress.done += 1;

    if !progress.cancel_requested {
        if let Some(next) = progress.queue.pop_front() {
            state.status = StatusMessage::new(
                Tone::Info,
                format!("Đang tạo {}/{} file .llc…", progress.done, progress.total),
            );
            return Some(Effect::ExportLlc(next));
        }
    }

    let cancelled = progress.cancel_requested && !progress.queue.is_empty();
    if let ConvertRun::Running(progress) = std::mem::take(&mut state.run) {
        finish_convert(state, progress, cancelled);
    }
    None
}

/// File đang ghi vẫn ghi xong; việc còn lại dừng khi kết quả của nó quay về.
fn cancel_convert(state: &mut AppState) {
    if let ConvertRun::Running(progress) = &mut state.run {
        progress.cancel_requested = true;
        state.status = StatusMessage::new(Tone::Info, "Đang hủy…");
    }
}

fn finish_convert(state: &mut AppState, progress: RunProgress, cancelled: bool) {
    let report = progress.into_report(cancelled);

    let (tone, text) = if cancelled {
        (
            Tone::Info,
            format!("Đã hủy: tạo được {}/{} file .llc", report.created, report.total),
        )
    } else if report.warnings > 0 {
        (
            Tone::Warning,
            format!(
                "Đã tạo {} file .llc, có {} cảnh báo",
                report.created, report.warnings
            ),
        )
    } else {
        (Tone::Success, format!("Đã tạo {} file .llc", report.created))
    };

    if !cancelled {
        state.push_toast(tone, text.clone());
    }
    state.status = StatusMessage::new(tone, text);
    state.run = ConvertRun::Finished(report);
}

// ---------------------------------------------------------------------------
// Dọn dẹp: thư mục và quét
// ---------------------------------------------------------------------------

/// Kết quả quét đã cũ khi danh sách timeline hoặc thư mục đổi: bỏ đi để không hiển thị sai, và
/// đánh dấu để quét lại.
fn invalidate_scan(state: &mut AppState) {
    state.scan_stale = true;
    state.background_scan = None;
    if matches!(state.scan, ScanRun::Idle) {
        return;
    }
    state.scan = ScanRun::Idle;
    state.review.clear();
}

/// Danh sách timeline đổi thì kết quả tìm footage, lần quét đang chờ và hộp thoại chọn lại đều
/// đã cũ.
fn timelines_changed(state: &mut AppState) {
    state.convert_outdated = true;
    invalidate_scan(state);
    drop_auto_task(state);
    state.auto.stale = true;
}

/// Bỏ việc nền đang chờ của chế độ Tự động (kết quả của nó sẽ bị bỏ qua), lần quét đang chờ và
/// hộp thoại chọn lại.
fn drop_auto_task(state: &mut AppState) {
    state.auto.busy = None;
    state.auto.request += 1;
    state.auto.scan_after = false;
    state.auto.relinking = false;
}

// ---------------------------------------------------------------------------
// Dọn dẹp: chế độ Tự động
// ---------------------------------------------------------------------------

/// Giao việc kiểm tra các file footage nếu cần. Chế độ Tùy chọn không cần; đang đọc timeline thì
/// đợi đọc xong.
fn locate_if_stale(state: &mut AppState) -> Option<Effect> {
    if state.folder_mode != FolderMode::Auto
        || !state.auto.stale
        || state.is_reading()
        || state.move_run.is_running()
    {
        return None;
    }
    state.auto.stale = false;
    state.auto.request += 1;

    let files: Vec<(PathBuf, Option<PathBuf>)> = cleanup::footage_files(state)
        .into_iter()
        .map(|path| {
            let relinked = state.auto.relinked.get(&paths::normalize(&path)).cloned();
            (path, relinked)
        })
        .collect();
    if files.is_empty() {
        state.auto.busy = None;
        state.auto.relinking = false;
        state.auto.located.clear();
        if std::mem::take(&mut state.auto.scan_after) {
            state.status = StatusMessage::new(Tone::Warning, NO_FOOTAGE_FOLDER);
        }
        rebuild_auto_folders(state);
        return None;
    }

    state.auto.busy = Some(AutoTask::Locating);
    Some(Effect::LocateFiles {
        request: state.auto.request,
        files,
    })
}

/// Tính lại thư mục rà soát từ nơi tìm thấy các file. Thư mục vẫn còn thì giữ mã và số file đã
/// quét; danh sách đổi thì kết quả quét cũ bị bỏ.
fn rebuild_auto_folders(state: &mut AppState) {
    let plan = cleanup::plan_folders(
        &state.auto.located,
        state.auto.recursive,
        &state.auto.excluded,
        paths::home_dir().as_deref(),
    );
    let previous = std::mem::take(&mut state.auto.folders);
    let unchanged = previous.len() == plan.folders.len()
        && previous
            .iter()
            .zip(&plan.folders)
            .all(|(old, (path, _))| old.path == *path);

    let mut folders = Vec::with_capacity(plan.folders.len());
    for (path, clips) in plan.folders {
        let folder = match previous.iter().find(|old| old.path == path) {
            Some(old) => ScanFolder {
                clips: Some(clips),
                ..old.clone()
            },
            None => ScanFolder {
                id: state.next_folder_id(),
                path,
                last_files: None,
                clips: Some(clips),
            },
        };
        folders.push(folder);
    }

    state.auto.folders = folders;
    state.auto.skipped = plan.skipped;
    state.auto.missing = plan.missing;
    if !unchanged {
        invalidate_scan(state);
    }
}

/// Đã kiểm tra xong các file: cập nhật thư mục, và nếu người dùng đang đợi quét thì quét luôn
/// (hoặc hỏi chọn lại file thiếu).
fn files_located(
    state: &mut AppState,
    request: u64,
    located: Vec<(PathBuf, Option<PathBuf>)>,
) -> Option<Effect> {
    if request != state.auto.request || state.auto.busy != Some(AutoTask::Locating) {
        return None;
    }
    state.auto.busy = None;
    state.auto.located = located;
    let previous = state.auto.missing.clone();
    rebuild_auto_folders(state);

    let missing = state.auto.missing.len();
    if missing == 0 {
        state.auto.relinking = false;
    } else if state.auto.scan_after {
        state.auto.relinking = true;
    }
    if missing > 0 {
        // Kiểm tra lại mỗi lần quay về cửa sổ: chỉ nhắc khi danh sách thiếu đổi.
        if state.page == Page::Cleanup && (state.auto.relinking || previous != state.auto.missing) {
            let text = if state.auto.relinking {
                format!("Còn thiếu {missing} file video: chọn thư mục khác hoặc bỏ qua")
            } else {
                format!("Không tìm thấy {missing} file video ghi trong timeline")
            };
            state.status = StatusMessage::new(Tone::Warning, text);
        }
        return None;
    }

    if !std::mem::take(&mut state.auto.scan_after) {
        return None;
    }
    if state.auto.folders.is_empty() {
        state.status = StatusMessage::new(Tone::Warning, NO_FOOTAGE_FOLDER);
        return None;
    }
    begin_scan(state, true)
}

fn open_relink(state: &mut AppState) {
    if state.move_run.is_running() || state.auto.missing.is_empty() {
        return;
    }
    state.auto.relinking = true;
}

/// Tìm các file thiếu trong những thư mục người dùng vừa chọn.
fn relink_folders(state: &mut AppState, roots: Vec<PathBuf>) -> Option<Effect> {
    if !state.auto.relinking || state.auto.busy.is_some() || roots.is_empty() {
        return None;
    }
    state.auto.request += 1;
    state.auto.busy = Some(AutoTask::Searching);
    state.status = StatusMessage::new(
        Tone::Info,
        format!("Đang tìm {} file…", state.auto.missing.len()),
    );
    Some(Effect::SearchFiles {
        request: state.auto.request,
        roots,
        wanted: state.auto.missing.clone(),
    })
}

fn files_found(state: &mut AppState, request: u64, found: Vec<(PathBuf, PathBuf)>) {
    if request != state.auto.request || state.auto.busy != Some(AutoTask::Searching) {
        return;
    }
    state.auto.busy = None;
    if found.is_empty() {
        state.status = StatusMessage::new(
            Tone::Warning,
            "Không tìm thấy file cần tìm trong thư mục vừa chọn",
        );
        return;
    }
    state.status = StatusMessage::new(Tone::Success, format!("Đã tìm lại {} file", found.len()));
    for (old, new) in found {
        state.auto.relinked.insert(paths::normalize(&old), new);
    }
    state.auto.stale = true;
}

/// "Bỏ qua và quét": quét những thư mục đã tìm được, file thiếu để sau.
fn skip_missing(state: &mut AppState) -> Option<Effect> {
    if !state.auto.relinking || state.auto.busy.is_some() {
        return None;
    }
    state.auto.relinking = false;
    state.auto.scan_after = false;
    if state.auto.folders.is_empty() {
        state.status = StatusMessage::new(Tone::Warning, NO_FOOTAGE_FOLDER);
        return None;
    }
    begin_scan(state, true)
}

fn cancel_relink(state: &mut AppState) {
    if !state.auto.relinking && !state.auto.scan_after {
        return;
    }
    if state.auto.busy == Some(AutoTask::Searching) {
        state.auto.busy = None;
        state.auto.request += 1;
    }
    let text = if state.auto.scan_after {
        "Đã bỏ lần quét đang chờ"
    } else {
        "Đã đóng hộp thoại chọn lại"
    };
    state.auto.relinking = false;
    state.auto.scan_after = false;
    state.status = StatusMessage::new(Tone::Info, text);
}

fn set_folder_mode(state: &mut AppState, mode: FolderMode) {
    if state.folder_mode == mode {
        return;
    }
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING_FOLDERS);
        return;
    }
    switch_mode(state, mode);
    state.status = StatusMessage::new(
        Tone::Info,
        match mode {
            FolderMode::Auto => "Tự động: lấy thư mục footage từ đường dẫn trong timeline",
            FolderMode::Manual => "Tùy chọn: tự thêm thư mục cần rà soát",
        },
    );
}

fn switch_mode(state: &mut AppState, mode: FolderMode) {
    // Kết quả quét thuộc về danh sách thư mục của chế độ cũ.
    invalidate_scan(state);
    drop_auto_task(state);
    state.folder_mode = mode;
    state.auto.stale = mode == FolderMode::Auto;
}

fn set_scan_subfolders(state: &mut AppState, recursive: bool) {
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING_FOLDERS);
        return;
    }
    if state.auto.recursive == recursive {
        return;
    }
    state.auto.recursive = recursive;
    rebuild_auto_folders(state);
    invalidate_scan(state);
}

fn exclude_auto_folder(state: &mut AppState, id: FolderId) {
    if state.move_run.is_running() {
        return;
    }
    let Some(folder) = state.auto.folders.iter().find(|folder| folder.id == id) else {
        return;
    };
    let path = folder.path.clone();
    state.auto.excluded.insert(paths::normalize(&path));
    rebuild_auto_folders(state);
    state.status = StatusMessage::new(
        Tone::Info,
        format!("Đã bỏ thư mục “{}” khỏi lần quét", path.display()),
    );
}

fn restore_auto_folders(state: &mut AppState) {
    if state.move_run.is_running() || state.auto.excluded.is_empty() {
        return;
    }
    state.auto.excluded.clear();
    rebuild_auto_folders(state);
    invalidate_scan(state);
    state.status = StatusMessage::new(Tone::Info, "Đã khôi phục các thư mục đã bỏ");
}

/// Clip chỉ nằm trong một timeline đọc lỗi sẽ bị coi là chưa dùng: nhắc người dùng.
fn warn_unreadable_timelines(state: &mut AppState) {
    let unreadable = cleanup::unreadable_timelines(state);
    if unreadable > 0 {
        state.push_toast(
            Tone::Warning,
            format!("{unreadable} timeline không đọc được: clip của chúng có thể bị tính là chưa dùng"),
        );
    }
}

fn add_scan_folders(state: &mut AppState, paths: Vec<PathBuf>) {
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING_FOLDERS);
        return;
    }
    // Tự thêm thư mục nghĩa là dùng chế độ Tùy chọn.
    let switched = state.folder_mode == FolderMode::Auto;
    if switched {
        switch_mode(state, FolderMode::Manual);
    }

    let mut added = 0usize;
    let mut skipped = 0usize;
    for path in paths {
        if state.has_folder(&path) {
            skipped += 1;
            continue;
        }
        let id = state.next_folder_id();
        state.folders.push(ScanFolder {
            id,
            path,
            last_files: None,
            clips: None,
        });
        added += 1;
    }

    if added == 0 {
        state.status = StatusMessage::new(Tone::Warning, "Thư mục đã có trong danh sách");
        return;
    }

    invalidate_scan(state);

    let mut text = format!("Đã thêm {added} thư mục");
    if switched {
        text.push_str(" (chế độ Tùy chọn)");
    }
    if skipped > 0 {
        text.push_str(&format!(", bỏ qua {skipped} thư mục trùng"));
    }
    let nested = !cleanup::nested_pairs(&state.folders).is_empty();
    if nested {
        text.push_str(". Có thư mục lồng nhau: file chung chỉ được quét một lần");
    }
    let tone = if nested { Tone::Warning } else { Tone::Success };
    state.status = StatusMessage::new(tone, text);
}

fn remove_scan_folder(state: &mut AppState, id: FolderId) {
    if state.move_run.is_running() {
        return;
    }
    if let Some(index) = state.folders.iter().position(|folder| folder.id == id) {
        let removed = state.folders.remove(index);
        invalidate_scan(state);
        state.status = StatusMessage::new(
            Tone::Info,
            format!("Đã bỏ thư mục “{}” khỏi danh sách", removed.path.display()),
        );
    }
}

fn clear_scan_folders(state: &mut AppState) {
    if state.move_run.is_running() || state.folders.is_empty() {
        return;
    }
    let count = state.folders.len();
    state.folders.clear();
    invalidate_scan(state);
    state.status = StatusMessage::new(Tone::Info, format!("Đã bỏ {count} thư mục khỏi danh sách"));
}

/// Xếp các thư mục vào hàng đợi và giao việc liệt kê thư mục đầu tiên. `announce`: người dùng tự
/// bấm quét, nên chuyển về tab Thư mục và báo khi xong.
fn begin_scan(state: &mut AppState, announce: bool) -> Option<Effect> {
    state.scan_stale = false;
    state.refresh_due = false;
    state.background_scan = None;
    let id = state.next_scan_id();
    match cleanup::prepare(state, id) {
        Err(reason) => {
            state.status = StatusMessage::new(Tone::Warning, reason);
            None
        }
        Ok(mut progress) => {
            progress.announce = announce;
            if announce {
                warn_unreadable_timelines(state);
                state.cleanup_view = CleanupView::Folders;
            }
            let effect = next_listing(&progress);
            state.status = StatusMessage::new(Tone::Info, progress.label());
            state.scan = ScanRun::Running(progress);
            effect
        }
    }
}

/// Quét ngầm: kết quả đang xem vẫn giữ nguyên cho tới khi có kết quả khác.
fn begin_background_scan(state: &mut AppState) -> Option<Effect> {
    let id = state.next_scan_id();
    let progress = cleanup::prepare(state, id).ok()?;
    let effect = next_listing(&progress);
    state.background_scan = Some(progress);
    effect
}

fn background_listed(
    state: &mut AppState,
    folder: FolderId,
    files: Vec<MediaFile>,
) -> Option<Effect> {
    let progress = state.background_scan.as_mut()?;
    if progress.pending.front().map(|(id, _)| *id) != Some(folder) {
        return None;
    }
    progress.pending.pop_front();
    cleanup::collect(progress, folder, files);
    if let Some(effect) = next_listing(progress) {
        return Some(effect);
    }

    let progress = state.background_scan.take()?;
    record_folder_files(state, &progress);
    let report = progress.into_report(false);
    let ScanRun::Finished(current) = &state.scan else {
        return None;
    };
    if current.same_results(&report) || state.review.confirming || state.move_run.is_running() {
        return None;
    }
    state.status = StatusMessage::new(
        Tone::Info,
        format!(
            "Đã cập nhật theo thay đổi trên đĩa: {} clip chưa dùng",
            report.unused.len()
        ),
    );
    state.review.reset(&report);
    state.scan = ScanRun::Finished(report);
    None
}

fn next_listing(progress: &ScanProgress) -> Option<Effect> {
    progress
        .pending
        .front()
        .map(|(folder, path)| Effect::ListFolder {
            scan: progress.id,
            folder: *folder,
            path: path.clone(),
            recursive: progress.recursive,
            skip: progress.skip.clone(),
        })
}

/// Đối chiếu file của thư mục vừa liệt kê xong rồi giao thư mục kế tiếp.
fn folder_listed(
    state: &mut AppState,
    scan: u64,
    folder: FolderId,
    files: Vec<MediaFile>,
) -> Option<Effect> {
    if state.background_scan.as_ref().is_some_and(|p| p.id == scan) {
        return background_listed(state, folder, files);
    }
    let ScanRun::Running(progress) = &mut state.scan else {
        return None;
    };
    // Kết quả của một lần quét đã hủy thì bỏ qua.
    if progress.id != scan || progress.pending.front().map(|(id, _)| *id) != Some(folder) {
        return None;
    }
    progress.pending.pop_front();
    cleanup::collect(progress, folder, files);

    if let Some(effect) = next_listing(progress) {
        state.status = StatusMessage::new(Tone::Info, progress.label());
        return Some(effect);
    }
    if let ScanRun::Running(progress) = std::mem::take(&mut state.scan) {
        finish_scan(state, progress, false);
    }
    None
}

fn cancel_scan(state: &mut AppState) {
    if !state.scan.is_running() {
        return;
    }
    if let ScanRun::Running(progress) = std::mem::take(&mut state.scan) {
        finish_scan(state, progress, true);
    }
}

/// Ghi lại số file của từng thư mục để hiện ở danh sách.
fn record_folder_files(state: &mut AppState, progress: &ScanProgress) {
    for (id, files) in &progress.folder_files {
        let folders = state.scan_folders_mut();
        if let Some(folder) = folders.iter_mut().find(|folder| folder.id == *id) {
            folder.last_files = Some(*files);
        }
    }
}

fn finish_scan(state: &mut AppState, progress: ScanProgress, cancelled: bool) {
    // Chỉ lần quét đầy đủ mới cho đúng số file của từng thư mục.
    if !cancelled {
        record_folder_files(state, &progress);
    }

    let announce = progress.announce;
    let report = progress.into_report(cancelled);

    let (tone, text) = if cancelled {
        (
            Tone::Info,
            format!("Đã hủy quét sau {} file", report.scanned),
        )
    } else if report.unused.is_empty() {
        (
            Tone::Success,
            format!("Quét xong {} file: không có clip nào chưa dùng", report.scanned),
        )
    } else {
        let tone = if report.unused_ratio() > cleanup::UNUSED_WARN_RATIO {
            Tone::Warning
        } else {
            Tone::Success
        };
        (
            tone,
            format!(
                "Quét xong {} file: {} clip chưa dùng ({})",
                report.scanned,
                report.unused.len(),
                format_size(report.unused_mb)
            ),
        )
    };

    if !cancelled && announce {
        state.push_toast(tone, text.clone());
    }
    state.status = StatusMessage::new(tone, text);
    state.scan = ScanRun::Finished(report);
    if let ScanRun::Finished(report) = &state.scan {
        state.review.reset(report);
    }
}

// ---------------------------------------------------------------------------
// Dọn dẹp: chọn lọc và di chuyển
// ---------------------------------------------------------------------------

/// Tính lại danh sách clip hiển thị sau khi chữ tìm kiếm, nhóm lọc hoặc việc chọn đổi.
fn refresh_review(state: &mut AppState) {
    if let ScanRun::Finished(report) = &state.scan {
        state.review.refresh(report);
    } else {
        state.review.visible.clear();
    }
}

fn toggle_unused(state: &mut AppState, index: usize, selected: bool) {
    if state.move_run.is_running() {
        return;
    }
    set_selected(state, index, selected);
    state.review.confirming = false;
    refresh_review(state);
}

/// Chọn hoặc bỏ chọn một clip, và nhớ lựa chọn đó qua các lần quét lại.
fn set_selected(state: &mut AppState, index: usize, selected: bool) {
    let Some(slot) = state.review.selected.get_mut(index) else {
        return;
    };
    *slot = selected;
    let ScanRun::Finished(report) = &state.scan else {
        return;
    };
    if let Some(clip) = report.unused.get(index) {
        let key = paths::normalize(&clip.path);
        if selected {
            state.review.kept.remove(&key);
        } else {
            state.review.kept.insert(key);
        }
    }
}

/// Chọn hoặc bỏ chọn mọi clip đang hiển thị (sau khi tìm kiếm và lọc).
fn select_visible(state: &mut AppState, selected: bool) {
    if state.move_run.is_running() {
        return;
    }
    for index in state.review.visible.clone() {
        set_selected(state, index, selected);
    }
    state.review.confirming = false;
    refresh_review(state);
}

/// Bấm "Di chuyển file": chưa làm gì cả, chỉ chuyển sang bước xác nhận cuối cùng.
fn request_move(state: &mut AppState) {
    if let Some(reason) = cleanup::move_blocker(state) {
        state.status = StatusMessage::new(Tone::Warning, reason);
        return;
    }
    state.review.confirming = true;
    // Danh sách không được đổi dưới tay người dùng khi đang xác nhận.
    state.background_scan = None;
    state.refresh_due = false;
    // Hiện danh sách để người dùng nhìn lại những gì sắp được chuyển.
    state.cleanup_view = CleanupView::Review;
    state.status = StatusMessage::new(
        Tone::Info,
        format!(
            "Hãy xác nhận: file không bị xóa, chỉ được chuyển vào thư mục {}",
            cleanup::HOLDING_DIR
        ),
    );
}

fn confirm_move(state: &mut AppState) -> Option<Effect> {
    if !state.review.confirming {
        return None;
    }
    state.review.confirming = false;

    match cleanup::prepare_move(state) {
        Err(reason) => {
            state.status = StatusMessage::new(Tone::Warning, reason);
            None
        }
        Ok(mut progress) => {
            let total = progress.total;
            let first = progress.queue.pop_front()?;
            state.move_run = MoveRun::Running(progress);
            state.cleanup_view = CleanupView::Result;
            state.status = StatusMessage::new(Tone::Info, format!("Đang chuyển 0/{total} clip…"));
            Some(Effect::MoveClip(first))
        }
    }
}

/// Ghi nhận một clip đã chuyển (hoặc lỗi) và giao clip kế tiếp.
fn clip_moved(state: &mut AppState, job: &MoveJob, outcome: MoveOutcome) -> Option<Effect> {
    let MoveRun::Running(progress) = &mut state.move_run else {
        return None;
    };
    cleanup::apply_move(progress, job, outcome);

    if !progress.cancel_requested {
        if let Some(next) = progress.queue.pop_front() {
            state.status = StatusMessage::new(
                Tone::Info,
                format!("Đang chuyển {}/{} clip…", progress.done, progress.total),
            );
            return Some(Effect::MoveClip(next));
        }
    }

    let cancelled = progress.cancel_requested && !progress.queue.is_empty();
    if let MoveRun::Running(progress) = std::mem::take(&mut state.move_run) {
        finish_move(state, progress, cancelled);
    }
    None
}

/// Clip đang chuyển dở vẫn chuyển xong; các clip còn lại dừng khi kết quả của nó quay về.
fn cancel_move(state: &mut AppState) {
    if let MoveRun::Running(progress) = &mut state.move_run {
        progress.cancel_requested = true;
        state.status = StatusMessage::new(Tone::Info, "Đang hủy: đợi clip hiện tại chuyển xong…");
    }
}

fn finish_move(state: &mut AppState, progress: MoveProgress, cancelled: bool) {
    let moved: HashSet<usize> = progress.moved_indices.iter().copied().collect();
    let report = progress.into_report(cancelled);

    // Bỏ các clip đã chuyển khỏi danh sách clip thừa. Clip bị lỗi hoặc đã bỏ chọn vẫn ở lại,
    // giữ nguyên trạng thái chọn của chúng.
    if let ScanRun::Finished(scan) = &mut state.scan {
        let before = std::mem::take(&mut scan.unused);
        let mut kept = Vec::with_capacity(before.len());
        let mut kept_selected = Vec::with_capacity(before.len());
        for (index, clip) in before.into_iter().enumerate() {
            if moved.contains(&index) {
                continue;
            }
            kept_selected.push(state.review.is_selected(index));
            kept.push(clip);
        }
        scan.unused_mb = kept.iter().map(UnusedClip::total_mb).sum();
        scan.unused = kept;
        state.review.selected = kept_selected;
    }
    refresh_review(state);

    let (tone, text) = if cancelled {
        (
            Tone::Info,
            format!(
                "Đã hủy: chuyển được {} clip ({})",
                report.moved,
                format_size(report.moved_mb)
            ),
        )
    } else if report.failed > 0 {
        (
            Tone::Warning,
            format!(
                "Đã chuyển {} clip ({}), {} clip lỗi",
                report.moved,
                format_size(report.moved_mb),
                report.failed
            ),
        )
    } else {
        (
            Tone::Success,
            format!(
                "Đã chuyển {} clip ({}) vào {}",
                report.moved,
                format_size(report.moved_mb),
                cleanup::HOLDING_DIR
            ),
        )
    };

    if !cancelled {
        state.push_toast(tone, text.clone());
    }
    state.status = StatusMessage::new(tone, text);
    state.move_run = MoveRun::Finished(report);
}

// ---------------------------------------------------------------------------
// Danh sách timeline
// ---------------------------------------------------------------------------

fn remove_timeline(state: &mut AppState, id: TimelineId) {
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING);
        return;
    }
    if let Some(index) = state.timelines.iter().position(|entry| entry.id == id) {
        let removed = state.timelines.remove(index);
        if state.timelines.is_empty() {
            state.review.kept.clear();
        }
        timelines_changed(state);
        state.status = StatusMessage::new(
            Tone::Info,
            format!("Đã xóa “{}” khỏi danh sách", removed.file_name),
        );
    }
}

fn toggle_sequence(state: &mut AppState, id: TimelineId, index: usize) {
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING);
        return;
    }
    let Some(entry) = state.timelines.iter_mut().find(|entry| entry.id == id) else {
        return;
    };
    let selected = entry.included().count();
    let Some(sequence) = entry.sequences.get_mut(index) else {
        return;
    };
    // Bỏ hết thì file không còn đóng góp gì mà vẫn hiện là hợp lệ: trang Dọn dẹp sẽ coi mọi
    // footage là chưa dùng.
    if sequence.included && selected == 1 {
        state.status = StatusMessage::new(Tone::Warning, LAST_SEQUENCE);
        return;
    }
    sequence.included = !sequence.included;
    let text = if sequence.included {
        format!("Đã tính thêm timeline “{}”", sequence.name)
    } else {
        format!("Đã bỏ timeline “{}”", sequence.name)
    };
    entry.chosen_by_user = true;
    entry.status = TimelineStatus::Valid {
        clip_count: entry.clip_count(),
    };
    timelines_changed(state);
    state.status = StatusMessage::new(Tone::Info, text);
}

fn clear_timelines(state: &mut AppState) {
    let count = state.timelines.len();
    if count == 0 {
        return;
    }
    if state.move_run.is_running() {
        state.status = StatusMessage::new(Tone::Warning, BUSY_MOVING);
        return;
    }
    state.timelines.clear();
    state.import_batch = Default::default();
    // Dự án mới: quên cả những gì đã chọn lại hoặc đã bỏ.
    state.auto.relinked.clear();
    state.auto.excluded.clear();
    state.review.kept.clear();
    timelines_changed(state);
    state.status = StatusMessage::new(Tone::Info, format!("Đã xóa {count} timeline khỏi danh sách"));
}

fn summarize_import(added: usize, skipped: usize, warnings: usize) -> StatusMessage {
    if added == 0 {
        return StatusMessage::new(
            Tone::Warning,
            format!("Đã bỏ qua {skipped} file vì đã có trong danh sách"),
        );
    }

    let mut text = format!("Đã nạp {added} file");
    if warnings > 0 {
        text.push_str(&format!(", {warnings} file có cảnh báo"));
    }
    if skipped > 0 {
        text.push_str(&format!(", bỏ qua {skipped} file trùng"));
    }

    let tone = if warnings > 0 {
        Tone::Warning
    } else {
        Tone::Success
    };
    StatusMessage::new(tone, text)
}

/// Thông báo sau khi bật/tắt bộ lọc: luôn nói rõ số bộ lọc đang bật để người dùng không
/// bị nhầm khi thấy số file xuất ra ít hơn số clip.
fn filters_status(settings: &ConvertSettings) -> StatusMessage {
    let active = settings.active_filters();
    if active == 0 {
        StatusMessage::new(
            Tone::Info,
            "Chưa bật bộ lọc nào: mọi clip trên timeline đều được xuất file .llc",
        )
    } else {
        StatusMessage::new(
            Tone::Warning,
            format!("Đang bật {active} bộ lọc: số file .llc xuất ra có thể ít hơn số clip"),
        )
    }
}

/// Thông báo sau khi đổi tùy chọn nơi lưu file .llc.
fn output_status(settings: &ConvertSettings) -> StatusMessage {
    if settings.needs_output_dir() {
        return StatusMessage::new(
            Tone::Warning,
            "Hãy chọn thư mục xuất: đang tắt lưu cạnh file media gốc",
        );
    }

    let text = match (&settings.fallback_dir, settings.save_next_to_source) {
        (Some(dir), true) => format!(
            "Lưu file .llc cạnh file media gốc, dự phòng vào {}",
            dir.display()
        ),
        (Some(dir), false) => format!("Lưu mọi file .llc vào {}", dir.display()),
        (None, _) => "Lưu file .llc cạnh file media gốc".to_string(),
    };
    StatusMessage::new(Tone::Info, text)
}
