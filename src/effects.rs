//! VIỆC NẶNG CHẠY NỀN.
//!
//! `Controller` không tự đụng vào đĩa: nó trả về các `Effect`, `AppRoot` chạy chúng ở luồng nền
//! bằng `perform` rồi đưa kết quả trở lại `Controller` dưới dạng `UiEvent`. Rust thuần, không
//! dính GPUI, nên viết test được.

use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::engine::project::{ProjectKind, CAPCUT_META};
use crate::events::UiEvent;
use crate::state::{ExportJob, FileStamp, FolderId, MoveJob, TimelineId};

/// File timeline đang theo dõi: (mã, đường dẫn, dấu ở lần đọc gần nhất).
pub type Watched = (TimelineId, PathBuf, Option<FileStamp>);

#[derive(Clone, Debug)]
pub enum Effect {
    /// Đọc một file timeline.
    InspectTimeline { id: TimelineId, path: PathBuf },
    /// Xem file timeline nào đã được ghi lại.
    CheckTimelines(Vec<Watched>),
    /// Xem các file media còn đó không và nặng bao nhiêu.
    CheckMedia(Vec<PathBuf>),
    /// Liệt kê file của một thư mục rà soát. `scan` là mã lần quét.
    ListFolder {
        scan: u64,
        folder: FolderId,
        path: PathBuf,
        recursive: bool,
        skip: Vec<String>,
    },
    /// Kiểm tra từng file footage: (đường dẫn trong XML, nơi đã chọn lại nếu có).
    LocateFiles {
        request: u64,
        files: Vec<(PathBuf, Option<PathBuf>)>,
    },
    /// Tìm các file `wanted` trong những thư mục `roots`.
    SearchFiles {
        request: u64,
        roots: Vec<PathBuf>,
        wanted: Vec<PathBuf>,
    },
    /// Ghi một file `.llc`.
    ExportLlc(ExportJob),
    /// Chuyển một clip cùng file đi kèm vào `Trash`.
    MoveClip(MoveJob),
    /// Mở thư mục bằng trình quản lý file (`AppRoot` làm, vì cần GPUI).
    OpenFolder(PathBuf),
}

/// Thực hiện một việc nặng và trả về sự kiện báo kết quả. Gọi ở luồng nền.
pub fn perform(effect: Effect, backend: &dyn Backend) -> Option<UiEvent> {
    match effect {
        Effect::InspectTimeline { id, path } => {
            // Lấy dấu trước khi đọc: file đổi trong lúc đọc sẽ được đọc lại.
            let stamp = project_stamp(backend, &path);
            Some(UiEvent::TimelineInspected(
                id,
                backend.inspect_timeline(&path),
                stamp,
            ))
        }
        Effect::CheckTimelines(watched) => {
            let changed = changed_files(watched, backend);
            (!changed.is_empty()).then_some(UiEvent::FilesChangedOnDisk(changed))
        }
        Effect::CheckMedia(paths) => Some(UiEvent::MediaChecked(
            paths
                .into_iter()
                .map(|path| {
                    let size = backend
                        .file_stamp(&path)
                        .map(|stamp| stamp.len as f64 / crate::engine::timeline::BYTES_PER_MB);
                    (path, size)
                })
                .collect(),
        )),
        Effect::ListFolder {
            scan,
            folder,
            path,
            recursive,
            skip,
        } => Some(UiEvent::FolderListed {
            scan,
            folder,
            files: backend.list_media(&path, recursive, &skip),
        }),
        Effect::LocateFiles { request, files } => {
            let located = files
                .into_iter()
                .map(|(original, relinked)| {
                    // Nơi đã chọn lại được ưu tiên; không còn ở đó thì thử lại đường dẫn cũ.
                    let found = relinked
                        .into_iter()
                        .chain([original.clone()])
                        .find(|path| backend.file_exists(path));
                    (original, found)
                })
                .collect();
            Some(UiEvent::FilesLocated { request, located })
        }
        Effect::SearchFiles {
            request,
            roots,
            wanted,
        } => Some(UiEvent::FilesFound {
            request,
            found: backend.find_files(&roots, &wanted),
        }),
        Effect::ExportLlc(job) => {
            let outcome = backend.export_llc(&job);
            Some(UiEvent::LlcExported(job, outcome))
        }
        Effect::MoveClip(job) => {
            let outcome = backend.move_to_holding(&job);
            Some(UiEvent::ClipMoved(job, outcome))
        }
        Effect::OpenFolder(_) => None,
    }
}

/// Các file có dấu khác lần đọc trước. File không còn thì giữ nguyên dữ liệu đã đọc.
pub fn changed_files(watched: Vec<Watched>, backend: &dyn Backend) -> Vec<(TimelineId, FileStamp)> {
    watched
        .into_iter()
        .filter_map(|(id, path, known)| {
            let current = project_stamp(backend, &path)?;
            (known != Some(current)).then_some((id, current))
        })
        .collect()
}

/// Dấu của một dự án. CapCut gồm hai file nên gộp cả hai: đổi file nào cũng nhận ra.
fn project_stamp(backend: &dyn Backend, path: &Path) -> Option<FileStamp> {
    let main = backend.file_stamp(path);
    if ProjectKind::of(path) != ProjectKind::CapCut {
        return main;
    }
    let meta = backend.file_stamp(&path.with_file_name(CAPCUT_META));
    match (main, meta) {
        (Some(main), Some(meta)) => Some(FileStamp {
            modified: main.modified.max(meta.modified),
            len: main.len + meta.len,
        }),
        (main, meta) => main.or(meta),
    }
}
