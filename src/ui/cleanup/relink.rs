//! HỘP THOẠI CHỌN LẠI (relink) của chế độ Tự động: hiện khi bấm "Quét lại" (hoặc "Chọn lại…") mà có
//! file video trong XML không còn ở chỗ cũ.
//!
//! Người dùng chọn (hoặc thả vào) thư mục đang chứa file; việc tìm chạy ở luồng nền
//! (`Effect::SearchFiles`). "Bỏ qua và quét" quét các thư mục đã tìm được.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex, Disableable as _};
use gpui_kit::*;

use crate::app::AppRoot;
use crate::events::UiEvent;
use crate::state::{AppState, Page};
use crate::theme::Palette;
use crate::ui::icons::{icon, Glyph};
use crate::ui::{emit, send, widgets};

/// Số thư mục cũ liệt kê trong hộp thoại, và số tên file của mỗi thư mục.
const MAX_GROUPS: usize = 4;
const MAX_NAMES: usize = 3;

/// Lớp phủ toàn cửa sổ chứa hộp thoại; `None` khi không cần hỏi.
pub fn render(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> Option<AnyElement> {
    if !state.auto.relinking || state.page != Page::Cleanup {
        return None;
    }
    // Hộp thoại chỉ có hai việc nền: tìm file, hoặc kiểm tra lại sau khi tìm.
    let busy = state.auto.busy.is_some();

    let header = h_flex()
        .w_full()
        .gap(px(10.))
        .px(px(16.))
        .py(px(12.))
        .border_b_1()
        .border_color(p.border)
        .child(
            h_flex()
                .flex_none()
                .size(px(32.))
                .justify_center()
                .rounded(px(8.))
                .bg(p.warning_wash)
                .child(icon(Glyph::FileX).size(px(16.)).text_color(p.warning)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Không tìm thấy file gốc"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(format!(
                            "{} file video ghi trong timeline không còn ở chỗ cũ.",
                            state.auto.missing.len()
                        )),
                ),
        );

    let hint = if busy {
        "Đang tìm…"
    } else {
        "Chọn thư mục đang chứa các file này (thư mục cha cũng được), hoặc thả thư mục vào đây. File được tìm theo tên, gồm cả thư mục con."
    };

    let footer = h_flex()
        .w_full()
        .justify_end()
        .gap(px(8.))
        .px(px(16.))
        .py(px(12.))
        .border_t_1()
        .border_color(p.border)
        .child(
            Button::new("cancel-relink")
                .ghost()
                .label("Hủy")
                .on_click(send::<ClickEvent>(cx, UiEvent::CancelRelink)),
        )
        .child(
            Button::new("skip-missing")
                .outline()
                .label("Bỏ qua và quét")
                .disabled(busy || state.auto.folders.is_empty())
                .on_click(send::<ClickEvent>(cx, UiEvent::SkipMissing)),
        )
        .child(
            Button::new("pick-relink-folder")
                .primary()
                .icon(icon(Glyph::FolderOpen))
                .label("Chọn thư mục…")
                .disabled(busy)
                .on_click(send::<ClickEvent>(cx, UiEvent::PickRelinkFolder)),
        );

    let dialog = widgets::card(p)
        .w(px(460.))
        .child(header)
        .child(missing_list(state, p))
        .child(
            div()
                .px(px(16.))
                .pb(px(12.))
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(hint),
        )
        .child(footer);

    // `occlude` chặn chuột tới phần bên dưới, kể cả thao tác thả của khung gốc, nên lớp phủ
    // tự nhận thư mục được thả vào.
    Some(
        div()
            .id("relink-overlay")
            .absolute()
            .top_0()
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.scrim)
            .occlude()
            .on_drop::<ExternalPaths>(emit(cx, |paths: &ExternalPaths| {
                UiEvent::DropPaths(paths.paths().to_vec())
            }))
            .child(dialog)
            .into_any_element(),
    )
}

/// File thiếu, gom theo thư mục cũ.
fn missing_list(state: &AppState, p: &Palette) -> impl IntoElement {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in &state.auto.missing {
        let folder = path
            .parent()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        groups.entry(folder).or_default().push(name);
    }

    let hidden = groups.len().saturating_sub(MAX_GROUPS);
    let mut rows: Vec<AnyElement> = groups
        .into_iter()
        .take(MAX_GROUPS)
        .map(|(folder, names)| {
            let mut text = names[..names.len().min(MAX_NAMES)].join(", ");
            if names.len() > MAX_NAMES {
                text.push_str(&format!(" và {} file khác", names.len() - MAX_NAMES));
            }
            v_flex()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(p.inset)
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(folder),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(text),
                )
                .into_any_element()
        })
        .collect();
    if hidden > 0 {
        rows.push(
            div()
                .text_size(px(12.))
                .text_color(p.text_muted)
                .child(format!("… và {hidden} thư mục khác"))
                .into_any_element(),
        );
    }

    v_flex()
        .w_full()
        .gap(px(6.))
        .px(px(16.))
        .py(px(12.))
        .children(rows)
}
