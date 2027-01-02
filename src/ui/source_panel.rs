//! CỘT NGUỒN (cột trái): điều hướng và khu vực nạp timeline (XML, `.drp`) dùng chung cho cả hai
//! tính năng.
//!
//! Từ trên xuống: logo + số phiên bản, hai nút chuyển trang (`page_bar`), tiêu đề + nút
//! "Xóa tất cả", khung thả file, danh sách file đã nạp (dự án nhiều timeline có thêm ô chọn
//! từng timeline bên dưới), và dòng trạng thái gần nhất ở đáy cột.
//! Việc thả file thật được bắt ở view gốc (`AppRoot::render`); khung thả file ở đây chỉ
//! đổi màu khi có file đang được kéo qua.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::AppRoot;
use crate::engine::project::{self, ProjectKind};
use crate::events::UiEvent;
use crate::state::{
    AppState, ProjectPart, SequenceFacts, TimelineEntry, TimelineStatus, APP_VERSION,
};
use crate::theme::Palette;
use crate::ui::icons::{icon, Glyph};
use crate::ui::{page_bar, send, widgets};

pub const PANEL_WIDTH: f32 = 296.0;
/// Chân cột cao bằng thanh hành động ở đáy không gian làm việc để hai đường kẻ thẳng hàng.
const STATUS_MIN_HEIGHT: f32 = 52.0;
/// Dòng trạng thái được xuống dòng tối đa 3 dòng (chữ 12px, giãn dòng 1.35).
const STATUS_TEXT_MAX_HEIGHT: f32 = 49.0;

pub fn render(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    v_flex()
        .w(px(PANEL_WIDTH))
        .h_full()
        .flex_none()
        .bg(p.panel)
        .border_r_1()
        .border_color(p.border)
        .child(brand(state, p))
        .child(page_bar::render(state, p, cx))
        .child(section_header(state, p, cx))
        .child(dropzone(p, cx))
        .child(timeline_list(state, p, cx))
        .child(status_line(state, p))
}

/// Logo, tên app kèm số phiên bản; nhãn "Giả lập" ở mép phải khi chạy với dữ liệu giả.
fn brand(state: &AppState, p: &Palette) -> impl IntoElement {
    h_flex()
        .flex_none()
        .h(px(52.))
        .px(px(14.))
        .gap(px(10.))
        .border_b_1()
        .border_color(p.border)
        .child(widgets::app_logo(32.))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("peaClean"),
                        )
                        .child(
                            div()
                                .pb(px(1.))
                                .text_size(px(11.))
                                .text_color(p.text_faint)
                                .child(format!("v{APP_VERSION}")),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(p.text_muted)
                        .child("Dọn source quay cho dựng phim"),
                ),
        )
        .when(state.mock_mode, |this| {
            this.child(widgets::badge("Giả lập", p.warning, p.warning_wash))
        })
}

/// Dòng trạng thái gần nhất, ghim ở đáy cột. Cột hẹp nên cho chữ xuống dòng thay vì cắt ngang.
fn status_line(state: &AppState, p: &Palette) -> impl IntoElement {
    let (tone_color, _) = p.tone(state.status.tone);

    v_flex()
        .flex_none()
        .w_full()
        .min_h(px(STATUS_MIN_HEIGHT))
        .justify_center()
        .px(px(14.))
        .py(px(8.))
        .border_t_1()
        .border_color(p.border)
        .child(
            h_flex()
                .items_start()
                .gap(px(8.))
                // Chấm sắc thái canh theo dòng chữ đầu tiên.
                .child(div().flex_none().mt(px(5.)).child(widgets::dot(tone_color)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .max_h(px(STATUS_TEXT_MAX_HEIGHT))
                        .overflow_hidden()
                        .text_size(px(12.))
                        .text_color(p.text_muted)
                        .child(SharedString::from(state.status.text.clone())),
                ),
        )
}

fn section_header(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let count = state.timelines.len();

    h_flex()
        .flex_none()
        .px(px(14.))
        .pt(px(12.))
        .pb(px(8.))
        .gap(px(8.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Timeline"),
        )
        .when(count > 0, |this| {
            this.child(widgets::badge(count.to_string(), p.text_muted, p.raised))
        })
        .child(div().flex_1())
        .child(
            Button::new("clear-timelines")
                .ghost()
                .xsmall()
                .icon(icon(Glyph::Trash))
                .label("Xóa tất cả")
                .disabled(count == 0)
                .on_click(send::<ClickEvent>(cx, UiEvent::ClearTimelines)),
        )
}

fn dropzone(p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let over_border = p.accent;
    let over_bg = p.accent_wash;

    div().flex_none().px(px(14.)).pb(px(10.)).child(
        v_flex()
            .id("timeline-dropzone")
            .relative()
            .h(px(124.))
            .px(px(14.))
            .items_center()
            .justify_center()
            .gap(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.inset)
            // Hiệu ứng khi đang kéo file qua khung.
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style.border_color(over_border).bg(over_bg)
            })
            .child(icon(Glyph::Upload).size(px(20.)).text_color(p.text_muted))
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Thả file dự án vào cửa sổ"),
            )
            .child(
                h_flex().mt(px(2.)).gap(px(4.)).justify_center().children(
                    [
                        (ProjectKind::CapCut, "CapCut"),
                        (ProjectKind::Resolve, ".drp"),
                        (ProjectKind::Premiere, ".prproj"),
                        (ProjectKind::Xml, ".xml"),
                    ]
                    .map(|(kind, text)| format_chip(kind, text, p)),
                ),
            )
            .child(
                div().mt(px(6.)).child(
                    Button::new("pick-timelines")
                        .outline()
                        .small()
                        .icon(icon(Glyph::FolderOpen))
                        .label("Chọn file…")
                        .on_click(send::<ClickEvent>(cx, UiEvent::PickTimelines)),
                ),
            )
            .child(ruler(p.border_strong)),
    )
}

/// Một loại file nhận được, cùng icon và màu với dòng file trong danh sách.
fn format_chip(kind: ProjectKind, text: &'static str, p: &Palette) -> impl IntoElement {
    let (color, wash) = p.project_colors(kind);
    let (glyph, _) = kind_style(kind);
    h_flex()
        .flex_none()
        .gap(px(3.))
        .px(px(5.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(wash)
        .text_size(px(11.))
        .text_color(color)
        .child(icon(glyph).size(px(11.)).text_color(color))
        .child(text)
}

/// Icon và tên của từng loại dự án (hình và chữ chung, không dùng logo của hãng).
fn kind_style(kind: ProjectKind) -> (Glyph, &'static str) {
    match kind {
        ProjectKind::CapCut => (Glyph::Smartphone, "CapCut"),
        ProjectKind::Resolve => (Glyph::Sliders, "Resolve"),
        ProjectKind::Premiere => (Glyph::Clapperboard, "Premiere"),
        ProjectKind::Xml => (Glyph::FileCode, "XML"),
        ProjectKind::Other => (Glyph::FileX, ""),
    }
}

/// Dải vạch chia như thước timecode ở mép dưới khung thả file.
fn ruler(color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .left(px(12.))
        .right(px(12.))
        .bottom(px(6.))
        .h(px(8.))
        .flex()
        .items_end()
        .justify_between()
        .children((0..25).map(move |i| {
            div()
                .w(px(1.))
                .h(px(if i % 6 == 0 { 8. } else { 4. }))
                .bg(color)
        }))
}

fn timeline_list(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let empty = state.timelines.is_empty();

    let mut rows: Vec<AnyElement> = Vec::new();
    for (index, entry) in state.timelines.iter().enumerate() {
        rows.push(timeline_row(index, entry, p, cx).into_any_element());
        for part in &entry.parts {
            rows.push(part_row(entry.kind, part, p).into_any_element());
        }
        if entry.sequences.len() > 1 {
            for (position, sequence) in entry.sequences.iter().enumerate() {
                let row = sequence_row(entry, position, sequence, p, cx);
                rows.push(row.into_any_element());
            }
        }
    }

    v_flex()
        .id("timeline-list")
        .flex_1()
        .min_h_0()
        .px(px(8.))
        .pb(px(8.))
        .gap(px(2.))
        .overflow_y_scroll()
        .when(empty, |this| {
            this.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(p.text_muted)
                    .child("Danh sách trống"),
            )
        })
        .children(rows)
}

fn timeline_row(
    index: usize,
    entry: &TimelineEntry,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    let (glyph, label) = kind_style(entry.kind);
    let (color, wash) = p.project_colors(entry.kind);
    let label = match entry.kind {
        ProjectKind::Other => project::extension(&entry.path).to_uppercase(),
        _ => label.to_string(),
    };
    // Lỗi phải nổi hơn nhận diện loại: ô icon chuyển sang màu cảnh báo.
    let (glyph, tile_fg, tile_bg, sub_text, sub_color) = match &entry.status {
        TimelineStatus::Valid { clip_count } => (
            glyph,
            color,
            wash,
            format!("{clip_count} clip hợp lệ"),
            p.text_muted,
        ),
        TimelineStatus::Unread => (
            glyph,
            color,
            wash,
            "Chờ đặc tả để đọc".to_string(),
            p.text_muted,
        ),
        TimelineStatus::Warning { reason } => (
            Glyph::FileX,
            p.warning,
            p.warning_wash,
            reason.clone(),
            p.warning,
        ),
        TimelineStatus::Reading => (
            glyph,
            p.text_muted,
            p.raised,
            "Đang đọc…".to_string(),
            p.text_muted,
        ),
    };
    let hover_bg = p.hover;

    h_flex()
        .id(("timeline-row", index))
        .w_full()
        .gap(px(9.))
        .pl(px(8.))
        .pr(px(4.))
        .py(px(6.))
        .rounded(px(8.))
        .hover(move |style| style.bg(hover_bg))
        .child(
            h_flex()
                .flex_none()
                .size(px(30.))
                .justify_center()
                .rounded(px(8.))
                .bg(tile_bg)
                .child(icon(glyph).size(px(15.)).text_color(tile_fg)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.file_name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(sub_color)
                        .child(sub_text),
                ),
        )
        .child(widgets::badge(label, color, wash))
        .child(
            Button::new(("timeline-remove", index))
                .ghost()
                .xsmall()
                .icon(icon(Glyph::Close))
                .tooltip("Xóa khỏi danh sách")
                .on_click(send::<ClickEvent>(cx, UiEvent::RemoveTimeline(entry.id))),
        )
}

/// Một file thành phần của dự án CapCut: có trong thư mục hay không.
fn part_row(kind: ProjectKind, part: &ProjectPart, p: &Palette) -> impl IntoElement {
    let (color, _) = p.project_colors(kind);
    let (glyph, glyph_color, text, text_color) = if part.found {
        (Glyph::Check, color, part.name.to_string(), p.text_muted)
    } else {
        (
            Glyph::Close,
            p.warning,
            format!("{} (không có)", part.name),
            p.warning,
        )
    };
    h_flex()
        .flex_none()
        .w_full()
        .gap(px(6.))
        .pl(px(20.))
        .pr(px(10.))
        .py(px(1.))
        .child(icon(glyph).size(px(11.)).text_color(glyph_color))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .text_color(text_color)
                .child(text),
        )
}

/// Một timeline bên trong file: bấm cả hàng để tính hoặc bỏ. Thụt vào một chút so với dòng file,
/// nhãn "TL" cùng màu với loại file.
fn sequence_row(
    entry: &TimelineEntry,
    position: usize,
    sequence: &SequenceFacts,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    let id = entry.id;
    let (tag_fg, tag_bg) = p.project_colors(entry.kind);
    let hover_bg = p.hover;
    let name_color = if sequence.included {
        p.text
    } else {
        p.text_muted
    };

    h_flex()
        .id(SharedString::from(format!(
            "sequence-row-{}-{position}",
            id.0
        )))
        .flex_none()
        .w_full()
        .gap(px(8.))
        .pl(px(18.))
        .pr(px(10.))
        .py(px(3.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(send::<ClickEvent>(
            cx,
            UiEvent::ToggleSequence(id, position),
        ))
        .child(widgets::checkbox(sequence.included, 14., p))
        .child(
            div()
                .flex_none()
                .px(px(4.))
                .rounded(px(4.))
                .bg(tag_bg)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tag_fg)
                .child("TL"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(name_color)
                .child(sequence.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.5))
                .text_color(p.text_muted)
                .child(format!("{} clip", sequence.clips.len())),
        )
}
