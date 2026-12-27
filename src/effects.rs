//! VIỆC NẶNG CHẠY NỀN.
//!
//! `Controller` không tự đụng vào đĩa: nó trả về các `Effect`, `AppRoot` chạy chúng ở luồng nền
//! bằng `perform` rồi đưa kết quả trở lại `Controller` dưới dạng `UiEvent`. Rust thuần, không
//! dính GPUI, nên viết test được.

use std::path::PathBuf;

use crate::backend::Backend;
use crate::events::UiEvent;
use crate::state::{ExportJob, FolderId, MoveJob, TimelineId};

#[derive(Clone, Debug)]
pub enum Effect {
    /// Đọc một file timeline.
    InspectTimeline { id: TimelineId, path: PathBuf },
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
        Effect::InspectTimeline { id, path } => Some(UiEvent::TimelineInspected(
            id,
            backend.inspect_timeline(&path),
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
