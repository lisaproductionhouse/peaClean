//! SỰ KIỆN TƯƠNG TÁC: mọi thứ người dùng có thể làm, mô tả bằng dữ liệu thuần.
//!
//! Giao diện không tự sửa trạng thái. Nó chỉ phát ra một `UiEvent`; `AppRoot::dispatch`
//! chuyển sự kiện đó cho `Controller`. Thêm tính năng mới = thêm một biến thể ở đây,
//! một nhánh trong `Controller::handle`, và một nút/vùng trong giao diện.

use std::path::PathBuf;

use crate::backend::{ExportOutcome, MoveOutcome, TimelineInspection};
use crate::state::{
    CleanupView, ConvertView, ExportJob, ExtendEdge, FileStamp, FilterKind, FolderId, FolderMode,
    MediaFile, MoveJob, Page, PreviewFilter, ReviewFilter, TimelineId,
};

#[derive(Clone, Debug)]
pub enum UiEvent {
    // --- Chung ---
    /// Bấm một nút chuyển trang.
    SelectPage(Page),

    // --- Nguồn Timeline XML (dùng chung) ---
    /// Bấm "Chọn file…" ở khung nạp Timeline XML.
    PickTimelines,
    /// Thả file vào cửa sổ (hoặc kết quả của hộp thoại chọn file).
    DropPaths(Vec<PathBuf>),
    /// Xóa một timeline khỏi danh sách.
    RemoveTimeline(TimelineId),
    /// Xóa tất cả timeline khỏi danh sách.
    ClearTimelines,
    /// Bật/tắt một timeline (theo thứ tự trong file) của một dự án `.drp`.
    ToggleSequence(TimelineId, usize),
    /// Tác vụ nền đã đọc xong một file timeline; kèm dấu của file lúc đọc.
    TimelineInspected(TimelineId, TimelineInspection, Option<FileStamp>),

    // --- Cập nhật theo thời gian thực ---
    /// Quay lại cửa sổ, hoặc bấm F5: kiểm tra lại mọi thứ trên đĩa.
    Refresh,
    /// File timeline có dấu khác lần đọc trước (mỗi nhịp theo dõi đều báo cho tới khi đọc lại).
    FilesChangedOnDisk(Vec<(TimelineId, FileStamp)>),
    /// Dung lượng (MB) của từng file media, `None` nếu không còn.
    MediaChecked(Vec<(PathBuf, Option<f64>)>),
    /// Không mở được hộp thoại chọn file của hệ điều hành.
    DialogFailed(String),

    // --- Chuyển đổi LLC: cấu hình ---
    /// Đổi khoảng an toàn (giây) ở một đầu của đoạn cắt.
    SetExtend(ExtendEdge, f64),
    /// Bật/tắt một bộ lọc loại trừ.
    SetFilterEnabled(FilterKind, bool),
    /// Đổi giá trị của một bộ lọc (MB, %, số phân đoạn).
    SetFilterValue(FilterKind, f64),
    /// Tắt cả bốn bộ lọc.
    DisableAllFilters,
    /// Bật/tắt lưu file .llc cạnh file media gốc.
    SetSaveNextToSource(bool),
    /// Bấm "Chọn thư mục…" cho thư mục xuất dự phòng / chung.
    PickOutputDir,
    /// Đặt (hoặc bỏ, với `None`) thư mục xuất dự phòng / chung.
    SetOutputDir(Option<PathBuf>),

    // --- Chuyển đổi LLC: xem trước và chạy ---
    /// Chuyển giữa các góc nhìn Cấu hình / Xem trước / Kết quả.
    SetConvertView(ConvertView),
    /// Đổi nhóm clip hiển thị ở góc nhìn Xem trước.
    SetPreviewFilter(PreviewFilter),
    /// Bấm "Chuyển đổi".
    StartConvert,
    /// Tác vụ nền đã ghi xong (hoặc lỗi) một file .llc.
    LlcExported(ExportJob, ExportOutcome),
    /// Bấm "Hủy" khi đang chuyển đổi.
    CancelConvert,
    /// Bấm "Mở thư mục" ở kết quả.
    OpenOutputDir(PathBuf),

    // --- Dọn dẹp clip ---
    /// Chuyển giữa các góc nhìn Thư mục / Clip thừa / Kết quả.
    SetCleanupView(CleanupView),
    /// Đổi cách chọn thư mục rà soát (Tự động / Tùy chọn).
    SetFolderMode(FolderMode),
    /// Chế độ Tự động: quét cả thư mục con hay không.
    SetScanSubfolders(bool),
    /// Chế độ Tự động: bỏ một thư mục khỏi lần quét.
    ExcludeAutoFolder(FolderId),
    /// Chế độ Tự động: đưa lại các thư mục đã bỏ.
    RestoreAutoFolders,
    /// Tác vụ nền đã kiểm tra xong các file footage: (đường dẫn trong XML, nơi tìm thấy).
    FilesLocated {
        request: u64,
        located: Vec<(PathBuf, Option<PathBuf>)>,
    },
    /// Bấm "Chọn lại…" ở dải báo thiếu file.
    OpenRelink,
    /// Bấm "Chọn thư mục…" trong hộp thoại chọn lại.
    PickRelinkFolder,
    /// Tìm file thiếu trong các thư mục này (kết quả hộp thoại, hoặc thả thư mục vào cửa sổ).
    RelinkFolders(Vec<PathBuf>),
    /// Tác vụ nền đã tìm xong: các cặp (đường dẫn cũ, đường dẫn mới).
    FilesFound {
        request: u64,
        found: Vec<(PathBuf, PathBuf)>,
    },
    /// Bấm "Bỏ qua và quét": quét các thư mục đã tìm được.
    SkipMissing,
    /// Đóng hộp thoại chọn lại và bỏ lần quét đang chờ.
    CancelRelink,
    /// Bấm "Thêm thư mục…" ở danh sách thư mục rà soát.
    PickScanFolder,
    /// Thêm thư mục rà soát (kết quả hộp thoại, hoặc thả thư mục vào cửa sổ).
    AddScanFolders(Vec<PathBuf>),
    /// Bỏ một thư mục khỏi danh sách rà soát.
    RemoveScanFolder(FolderId),
    /// Bỏ tất cả thư mục khỏi danh sách rà soát.
    ClearScanFolders,
    /// Bấm "Quét và so sánh".
    StartScan,
    /// Tác vụ nền đã liệt kê xong một thư mục của lần quét `scan`.
    FolderListed {
        scan: u64,
        folder: FolderId,
        files: Vec<MediaFile>,
    },
    /// Bấm "Hủy" khi đang quét.
    CancelScan,

    // --- Dọn dẹp clip: chọn lọc và di chuyển ---
    /// Đổi chữ tìm kiếm trong danh sách clip thừa.
    SetReviewQuery(String),
    /// Đổi nhóm clip hiển thị (tất cả / sẽ chuyển / giữ lại).
    SetReviewFilter(ReviewFilter),
    /// Chọn hoặc bỏ chọn một clip; file đi kèm của nó đi theo.
    ToggleUnused(usize, bool),
    /// Chọn tất cả hoặc bỏ chọn tất cả các clip đang hiển thị.
    SelectVisible(bool),
    /// Bấm "Di chuyển file": chuyển sang bước xác nhận cuối cùng.
    RequestMove,
    /// Bấm "Quay lại" ở bước xác nhận.
    CancelConfirmMove,
    /// Bấm "Xác nhận di chuyển".
    ConfirmMove,
    /// Tác vụ nền đã chuyển xong (hoặc lỗi) một clip.
    ClipMoved(MoveJob, MoveOutcome),
    /// Bấm "Hủy" khi đang di chuyển.
    CancelMove,
    /// Bấm "Mở" ở một thư mục `Trash` trong kết quả.
    OpenHoldingDir(PathBuf),

    // --- Thông báo nổi ---
    /// Đóng một thông báo nổi.
    DismissToast(u64),
    /// Nhịp của bộ đếm thời gian: các thông báo nổi tự biến mất sau một lúc.
    ToastTick,
}
