//! GÓC NHÌN "THƯ MỤC" của trang Dọn dẹp clip.
//!
//! Hai khối:
//! - "Thư mục cần rà soát", có hai chế độ:
//!   - Tự động (mặc định): thư mục chứa các file video mà timeline dùng, tìm từ đường dẫn trong
//!     XML. Bỏ được từng thư mục; file không còn ở chỗ cũ thì báo và cho chọn lại (`relink`).
//!   - Tùy chọn: người dùng tự thêm thư mục bằng nút "Thêm thư mục…" hoặc thả thư mục vào cửa sổ
//!     (xem `Controller::handle_drop`), kèm cảnh báo khi các thư mục lồng nhau (cha - con).
//! - "Kết quả quét": tiến trình khi đang quét và tóm tắt khi quét xong (số file, đã dùng,
//!   chưa dùng, dung lượng giải phóng được), kèm cảnh báo nổi bật nếu tỷ lệ chưa dùng quá cao.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::AppRoot;
use crate::cleanup::{self, UNUSED_WARN_RATIO};
use crate::events::UiEvent;
use crate::plan::format_size;
use crate::state::{
    AppState, AutoTask, FolderId, FolderMode, ScanFolder, ScanProgress, ScanReport, ScanRun,
    SkippedFolder,
};
use crate::theme::Palette;
use crate::ui::icons::{icon, Glyph};
use crate::ui::{emit, send, widgets};

const MANUAL_INFO: &str = "Ứng dụng không xóa file. Clip chưa dùng sẽ được chuyển vào thư mục Trash ngay trong thư mục gốc tương ứng, giữ nguyên cấu trúc thư mục con.";
const AUTO_INFO: &str = "Thư mục lấy từ đường dẫn video trong timeline, trừ gốc ổ đĩa và thư mục chung như Desktop, Downloads. Ứng dụng không xóa file: clip chưa dùng được chuyển vào thư mục Trash trong thư mục được quét.";

pub fn render(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap(px(8.))
        .child(folders_card(state, p, cx))
        .child(scan_card(state, p))
}

// ---------------------------------------------------------------------------
// Khối 1: thư mục cần rà soát
// ---------------------------------------------------------------------------

fn folders_card(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let auto = state.folder_mode == FolderMode::Auto;
    let scanning = state.scan.is_running();

    let right = h_flex()
        .gap(px(6.))
        .child(widgets::info_tip(
            "folders-info",
            if auto { AUTO_INFO } else { MANUAL_INFO },
        ))
        .when(!auto, |this| {
            this.child(
                Button::new("clear-scan-folders")
                    .ghost()
                    .xsmall()
                    .label("Xóa hết")
                    .disabled(scanning || state.folders.is_empty())
                    .on_click(send::<ClickEvent>(cx, UiEvent::ClearScanFolders)),
            )
            .child(
                Button::new("add-scan-folder")
                    .outline()
                    .small()
                    .icon(icon(Glyph::Plus))
                    .label("Thêm thư mục…")
                    .disabled(scanning)
                    .on_click(send::<ClickEvent>(cx, UiEvent::PickScanFolder)),
            )
        });

    let mode = mode_row(state, p, cx).into_any_element();
    let body = if auto {
        auto_body(state, p, cx)
    } else {
        manual_body(state, p, cx)
    };

    widgets::panel(p, Glyph::FolderOpen, "Thư mục cần rà soát", right)
        .child(mode)
        .child(body)
}

/// Hàng chọn chế độ; chế độ Tự động có thêm công tắc quét cả thư mục con.
fn mode_row(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let current = state.folder_mode;
    let tabs: Vec<AnyElement> = FolderMode::ALL
        .iter()
        .map(|&mode| {
            widgets::tab(
                mode.element_id(),
                mode.label(),
                None,
                mode == current,
                p,
                send::<ClickEvent>(cx, UiEvent::SetFolderMode(mode)),
            )
            .into_any_element()
        })
        .collect();
    let description = match current {
        FolderMode::Auto => "Theo đường dẫn video trong timeline",
        FolderMode::Manual => "Tự thêm thư mục cần rà soát",
    };

    h_flex()
        .w_full()
        .gap(px(10.))
        .px(px(14.))
        .py(px(8.))
        .border_b_1()
        .border_color(p.border)
        .child(widgets::tab_bar(tabs, p))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(description),
        )
        .when(current == FolderMode::Auto, |this| {
            this.child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        Switch::new("scan-subfolders")
                            .checked(state.auto.recursive)
                            .small()
                            .on_click(emit(cx, |on: &bool| UiEvent::SetScanSubfolders(*on))),
                    )
                    .child(div().text_size(px(12.)).child("Gồm thư mục con")),
            )
        })
}

/// Danh sách thư mục của chế độ Tự động.
fn auto_body(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> AnyElement {
    let auto = &state.auto;
    let scanning = state.scan.is_running();

    if auto.folders.is_empty() && (auto.busy == Some(AutoTask::Locating) || state.is_reading()) {
        return hint("Đang tìm thư mục footage…", p).into_any_element();
    }
    if state.summary().valid == 0 {
        return empty_folders(
            "Chưa có timeline hợp lệ",
            "Nạp file timeline ở cột trái: thư mục footage sẽ được tìm tự động.",
            p,
        )
        .into_any_element();
    }
    if auto.folders.is_empty()
        && auto.skipped.is_empty()
        && auto.missing.is_empty()
        && auto.excluded.is_empty()
    {
        return empty_folders(
            "Timeline không dùng file video nào",
            "Chuyển sang “Tùy chọn” để tự thêm thư mục cần rà soát.",
            p,
        )
        .into_any_element();
    }

    let total = auto.folders.len() + auto.skipped.len();
    let mut rows: Vec<AnyElement> = Vec::with_capacity(total);
    for (index, folder) in auto.folders.iter().enumerate() {
        let clips = folder.clips.unwrap_or(0);
        let row = RowInfo {
            status: match folder.last_files {
                Some(files) => format!("{clips} đang dùng · {files} file"),
                None => format!("{clips} clip đang dùng"),
            },
            nested: false,
            remove_tip: "Không quét thư mục này",
            remove: UiEvent::ExcludeAutoFolder(folder.id),
        };
        let last = index + 1 == total;
        rows.push(folder_row(index, folder, row, last, scanning, p, cx).into_any_element());
    }
    for (index, folder) in auto.skipped.iter().enumerate() {
        let last = auto.folders.len() + index + 1 == total;
        rows.push(skipped_row(folder, last, p).into_any_element());
    }

    v_flex()
        .w_full()
        .children(rows)
        .when(!auto.missing.is_empty(), |this| {
            this.child(missing_banner(auto.missing.len(), scanning, p, cx))
        })
        .when(!auto.excluded.is_empty(), |this| {
            this.child(excluded_note(auto.excluded.len(), scanning, p, cx))
        })
        .into_any_element()
}

/// Danh sách thư mục người dùng tự thêm.
fn manual_body(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> AnyElement {
    let scanning = state.scan.is_running();
    let count = state.folders.len();
    if count == 0 {
        return empty_folders(
            "Chưa có thư mục nào",
            "Thả thư mục chứa footage vào cửa sổ, hoặc bấm “Thêm thư mục…”.",
            p,
        )
        .into_any_element();
    }

    let nested = cleanup::nested_ids(&state.folders);
    let pairs = cleanup::nested_pairs(&state.folders);
    let rows: Vec<AnyElement> = state
        .folders
        .iter()
        .enumerate()
        .map(|(index, folder)| {
            let row = RowInfo {
                status: match folder.last_files {
                    Some(files) => format!("{files} file"),
                    None => "Chưa quét".to_string(),
                },
                nested: nested.contains(&folder.id),
                remove_tip: "Bỏ thư mục này",
                remove: UiEvent::RemoveScanFolder(folder.id),
            };
            let last = index + 1 == count;
            folder_row(index, folder, row, last, scanning, p, cx).into_any_element()
        })
        .collect();
    let warning = (!pairs.is_empty()).then(|| nested_warning(&state.folders, &pairs, p));

    v_flex()
        .w_full()
        .children(rows)
        .when_some(warning, |this, banner| this.child(banner))
        .into_any_element()
}

/// Phần khác nhau giữa hai chế độ của một dòng thư mục.
struct RowInfo {
    status: String,
    nested: bool,
    remove_tip: &'static str,
    remove: UiEvent,
}

fn folder_row(
    index: usize,
    folder: &ScanFolder,
    row: RowInfo,
    last: bool,
    scanning: bool,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    let name = short_name(&folder.path);
    let parent = folder
        .path
        .parent()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let hover_bg = p.hover;

    h_flex()
        .id(("scan-folder", index))
        .w_full()
        .gap(px(10.))
        .px(px(14.))
        .py(px(8.))
        .when(!last, |this| this.border_b_1().border_color(p.border))
        .hover(move |style| style.bg(hover_bg))
        .child(
            h_flex()
                .flex_none()
                .size(px(30.))
                .justify_center()
                .rounded(px(8.))
                .bg(p.accent_wash)
                .child(icon(Glyph::FolderOpen).size(px(15.)).text_color(p.accent)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(parent),
                ),
        )
        .when(row.nested, |this| {
            this.child(widgets::badge("Lồng nhau", p.warning, p.warning_wash))
        })
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(row.status),
        )
        .child(
            Button::new(("remove-scan-folder", index))
                .ghost()
                .xsmall()
                .icon(icon(Glyph::Close))
                .tooltip(row.remove_tip)
                .disabled(scanning)
                .on_click(send::<ClickEvent>(cx, row.remove)),
        )
}

/// Thư mục footage mà chế độ Tự động không quét, kèm lý do.
fn skipped_row(folder: &SkippedFolder, last: bool, p: &Palette) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap(px(10.))
        .px(px(14.))
        .py(px(8.))
        .when(!last, |this| this.border_b_1().border_color(p.border))
        .child(
            h_flex()
                .flex_none()
                .size(px(30.))
                .justify_center()
                .rounded(px(8.))
                .bg(p.warning_wash)
                .child(icon(Glyph::Alert).size(px(15.)).text_color(p.warning)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(p.text_muted)
                        .child(folder.path.display().to_string()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(format!(
                            "{} · {} clip đang dùng",
                            folder.reason, folder.clips
                        )),
                ),
        )
        .child(widgets::badge("Bỏ qua", p.warning, p.warning_wash))
}

/// Dải báo còn file video không tìm thấy, kèm nút mở hộp thoại chọn lại.
fn missing_banner(
    count: usize,
    scanning: bool,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap(px(8.))
        .px(px(14.))
        .py(px(8.))
        .border_t_1()
        .border_color(p.border)
        .bg(p.warning_wash)
        .child(icon(Glyph::Alert).size(px(14.)).text_color(p.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .text_color(p.warning)
                .child(format!(
                    "Không tìm thấy {count} file video ghi trong timeline (ổ đĩa chưa cắm hoặc file đã chuyển chỗ)."
                )),
        )
        .child(
            Button::new("open-relink")
                .outline()
                .xsmall()
                .label("Chọn lại…")
                .disabled(scanning)
                .on_click(send::<ClickEvent>(cx, UiEvent::OpenRelink)),
        )
}

fn excluded_note(
    count: usize,
    scanning: bool,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap(px(8.))
        .px(px(14.))
        .py(px(6.))
        .border_t_1()
        .border_color(p.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(format!("Đã bỏ {count} thư mục khỏi lần quét.")),
        )
        .child(
            Button::new("restore-auto-folders")
                .ghost()
                .xsmall()
                .label("Khôi phục")
                .disabled(scanning)
                .on_click(send::<ClickEvent>(cx, UiEvent::RestoreAutoFolders)),
        )
}

fn empty_folders(title: &'static str, detail: &'static str, p: &Palette) -> impl IntoElement {
    v_flex()
        .w_full()
        .items_center()
        .gap(px(4.))
        .px(px(24.))
        .py(px(28.))
        .child(
            icon(Glyph::FolderOpen)
                .size(px(22.))
                .text_color(p.text_muted),
        )
        .child(
            div()
                .mt(px(4.))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .text_center()
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(detail),
        )
}

/// Dải cảnh báo khi có thư mục chứa thư mục khác trong danh sách.
fn nested_warning(
    folders: &[ScanFolder],
    pairs: &[(FolderId, FolderId)],
    p: &Palette,
) -> Div {
    let find = |id: FolderId| folders.iter().find(|folder| folder.id == id);
    let lines: Vec<String> = pairs
        .iter()
        .take(3)
        .filter_map(|&(parent, child)| {
            let parent = find(parent)?;
            let child = find(child)?;
            Some(format!(
                "“{}” đã chứa “{}”",
                short_name(&parent.path),
                short_name(&child.path)
            ))
        })
        .collect();

    h_flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .border_t_1()
        .border_color(p.border)
        .bg(p.warning_wash)
        .child(icon(Glyph::Alert).size(px(14.)).text_color(p.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .text_color(p.warning)
                .child(format!(
                    "Thư mục lồng nhau: {}. File chung chỉ được quét một lần.",
                    lines.join("; ")
                )),
        )
}

/// Tên thư mục (thành phần cuối của đường dẫn); đường dẫn gốc như `D:/` thì hiện nguyên.
fn short_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

// ---------------------------------------------------------------------------
// Khối 2: kết quả quét
// ---------------------------------------------------------------------------

fn scan_card(state: &AppState, p: &Palette) -> impl IntoElement {
    let (badge, body): (Div, AnyElement) = match &state.scan {
        ScanRun::Idle => (
            widgets::badge("Chưa quét", p.text_muted, p.raised),
            hint(
                match state.folder_mode {
                    FolderMode::Auto => {
                        "Bấm “Quét và so sánh” để đối chiếu các thư mục trên với timeline đã nạp."
                    }
                    FolderMode::Manual => {
                        "Thêm thư mục rồi bấm “Quét và so sánh” để đối chiếu với các timeline đã nạp."
                    }
                },
                p,
            )
            .into_any_element(),
        ),
        ScanRun::Running(progress) => (
            widgets::badge(
                format!("Đang quét {}/{}", progress.current_folder(), progress.folders),
                p.info,
                p.info_wash,
            ),
            running_body(progress, p).into_any_element(),
        ),
        ScanRun::Finished(report) => (
            if report.cancelled {
                widgets::badge("Đã hủy", p.warning, p.warning_wash)
            } else {
                widgets::badge("Hoàn tất", p.accent, p.accent_wash)
            },
            finished_body(report, p).into_any_element(),
        ),
    };

    widgets::panel(p, Glyph::Search, "Kết quả quét", badge).child(body)
}

fn hint(text: &'static str, p: &Palette) -> impl IntoElement {
    div()
        .px(px(14.))
        .py(px(16.))
        .text_size(px(12.5))
        .text_color(p.text_muted)
        .child(text)
}

fn running_body(progress: &ScanProgress, p: &Palette) -> impl IntoElement {
    h_flex().w_full().px(px(14.)).py(px(16.)).child(widgets::progress_line(
        progress.fraction(),
        format!(
            "Đang đối chiếu thư mục {}/{} với clip đã dùng trên timeline ({} file đã xong)…",
            progress.current_folder(),
            progress.folders,
            progress.done
        ),
        p,
    ))
}

fn finished_body(report: &ScanReport, p: &Palette) -> impl IntoElement {
    let counts = h_flex()
        .w_full()
        .flex_wrap()
        .gap(px(20.))
        .px(px(14.))
        .py(px(12.))
        .child(widgets::count_chip(
            p.text_faint,
            report.scanned,
            "file đã quét",
            p,
        ))
        .child(widgets::count_chip(p.accent, report.used, "đã dùng", p))
        .child(widgets::count_chip(
            if report.unused.is_empty() {
                p.text_faint
            } else {
                p.warning
            },
            report.unused.len(),
            "chưa dùng",
            p,
        ))
        .when(!report.unused.is_empty(), |this| {
            this.child(
                div()
                    .text_color(p.text_muted)
                    .child(format!("giải phóng được {}", format_size(report.unused_mb))),
            )
        });

    // Tỷ lệ "chưa dùng" quá cao thường nghĩa là còn thiếu file XML của một số timeline.
    let too_many = !report.cancelled && report.unused_ratio() > UNUSED_WARN_RATIO;
    let warning = h_flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .border_t_1()
        .border_color(p.border)
        .bg(p.warning_wash)
        .child(icon(Glyph::Alert).size(px(14.)).text_color(p.warning))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .text_color(p.warning)
                .child(format!(
                    "Hơn một nửa số file media ({:.0}%) bị đánh dấu chưa dùng. Hãy kiểm tra đã nạp và chọn đủ mọi timeline chưa trước khi dọn.",
                    report.unused_ratio() * 100.0
                )),
        );

    v_flex()
        .w_full()
        .child(counts)
        .when(too_many, |this| this.child(warning))
}
