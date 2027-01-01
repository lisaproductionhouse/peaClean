//! PHÍM TẮT TOÀN ỨNG DỤNG.
//!
//! | Phím                | Việc                                                         |
//! |---------------------|--------------------------------------------------------------|
//! | Ctrl/Cmd + 1        | trang Dọn dẹp clip                                           |
//! | Ctrl/Cmd + 2        | trang Chuyển đổi LLC                                         |
//! | Ctrl/Cmd + O        | thêm file timeline                                           |
//! | Ctrl/Cmd + Enter    | thực hiện việc chính của trang (Chuyển đổi, Di chuyển file)  |
//! | F5                  | làm mới: kiểm tra lại file trên đĩa, quét lại                |
//! | Esc                 | hủy việc đang chạy, hoặc thoát bước xác nhận di chuyển        |
//!
//! Các phím gắn với hành động ở cấp ứng dụng (`App::on_action`) nên hoạt động bất kể phần tử nào
//! đang được focus. Riêng "Xác nhận di chuyển" cố ý KHÔNG có phím tắt: phải bấm chuột.

use gpui_kit::*;

use crate::app::AppRoot;
use crate::events::UiEvent;
use crate::state::{AppState, Page, ScanRun};

actions!(
    peaclean,
    [
        ShowConvertPage,
        ShowCleanupPage,
        AddTimelines,
        RunPrimary,
        RefreshNow,
        CancelCurrent
    ]
);

/// Gắn phím vào các hành động. Gọi một lần khi khởi động, sau `gpui_kit::init`.
pub fn bind_keys(cx: &mut App) {
    // Trên macOS là Cmd, các hệ điều hành khác là Ctrl. `KeyBinding::new` đòi chuỗi
    // `&'static str` nên viết sẵn cả hai bộ, không ghép bằng `format!`.
    let [cleanup, convert, add, run] = if cfg!(target_os = "macos") {
        ["cmd-1", "cmd-2", "cmd-o", "cmd-enter"]
    } else {
        ["ctrl-1", "ctrl-2", "ctrl-o", "ctrl-enter"]
    };

    cx.bind_keys([
        KeyBinding::new(cleanup, ShowCleanupPage, None),
        KeyBinding::new(convert, ShowConvertPage, None),
        KeyBinding::new(add, AddTimelines, None),
        KeyBinding::new(run, RunPrimary, None),
        KeyBinding::new("f5", RefreshNow, None),
        KeyBinding::new("escape", CancelCurrent, None),
    ]);
}

/// Nối các hành động với view gốc. Gọi khi tạo `AppRoot`.
pub fn register(cx: &mut Context<AppRoot>) {
    let weak = cx.weak_entity();
    bind::<ShowConvertPage>(&weak, cx, |_| Some(UiEvent::SelectPage(Page::Convert)));
    bind::<ShowCleanupPage>(&weak, cx, |_| Some(UiEvent::SelectPage(Page::Cleanup)));
    bind::<AddTimelines>(&weak, cx, |_| Some(UiEvent::PickTimelines));
    bind::<RunPrimary>(&weak, cx, primary_event);
    bind::<RefreshNow>(&weak, cx, refresh_event);
    bind::<CancelCurrent>(&weak, cx, cancel_event);
}

fn bind<A: Action>(
    weak: &WeakEntity<AppRoot>,
    cx: &mut App,
    event: impl Fn(&AppState) -> Option<UiEvent> + 'static,
) {
    let weak = weak.clone();
    cx.on_action(move |_: &A, cx: &mut App| {
        weak.update(cx, |root, cx| {
            if let Some(event) = event(root.state()) {
                root.dispatch(event, cx);
            }
        })
        .ok();
    });
}

/// Việc chính của trang hiện tại, hoặc `None` nếu đang bận hay đang chờ xác nhận.
fn primary_event(state: &AppState) -> Option<UiEvent> {
    match state.page {
        Page::Convert => {
            if state.run.is_running() {
                None
            } else {
                Some(UiEvent::StartConvert)
            }
        }
        Page::Cleanup => {
            if state.scan.is_running() || state.move_run.is_running() || state.review.confirming {
                return None;
            }
            // Hộp thoại chọn lại đang mở: việc chính là chọn thư mục.
            if state.auto.relinking {
                let idle = state.auto.busy.is_none();
                return idle.then_some(UiEvent::PickRelinkFolder);
            }
            // Quét là việc tự động; phím này chỉ thực hiện.
            match &state.scan {
                ScanRun::Finished(report) if !report.cancelled => Some(UiEvent::RequestMove),
                _ => None,
            }
        }
    }
}

/// Làm mới thủ công. Lượt quét đã hủy (hoặc chưa chạy được) thì quét lại luôn.
fn refresh_event(state: &AppState) -> Option<UiEvent> {
    let waiting = match &state.scan {
        ScanRun::Finished(report) => report.cancelled,
        ScanRun::Idle => true,
        ScanRun::Running(_) => false,
    };
    if state.page == Page::Cleanup && waiting {
        Some(UiEvent::StartScan)
    } else {
        Some(UiEvent::Refresh)
    }
}

/// Việc "hủy" hợp lý nhất vào lúc này, hoặc `None` nếu không có gì để hủy.
fn cancel_event(state: &AppState) -> Option<UiEvent> {
    if state.move_run.is_running() {
        Some(UiEvent::CancelMove)
    } else if state.scan.is_running() {
        Some(UiEvent::CancelScan)
    } else if state.page == Page::Cleanup && (state.auto.relinking || state.auto.scan_after) {
        Some(UiEvent::CancelRelink)
    } else if state.run.is_running() {
        Some(UiEvent::CancelConvert)
    } else if state.review.confirming {
        Some(UiEvent::CancelConfirmMove)
    } else {
        None
    }
}
