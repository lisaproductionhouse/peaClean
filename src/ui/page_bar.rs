//! THANH CHUYỂN TRANG: hai nút trang đặt ở đầu cột trái, ngay dưới logo peaClean.
//!
//! Trang "Chuyển đổi LLC" có thêm huy hiệu phễu + số khi đang bật bộ lọc loại trừ, để người
//! dùng luôn thấy bộ lọc đang ảnh hưởng đến số file xuất ra, kể cả khi đang ở trang khác.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::AppRoot;
use crate::events::UiEvent;
use crate::state::{AppState, Page};
use crate::theme::Palette;
use crate::ui::icons::{icon, Glyph};
use crate::ui::{page_glyph, send};

/// Hàng hai nút trang, rộng bằng cột chứa nó (hai nút chia đều).
pub fn render(state: &AppState, p: &Palette, cx: &mut Context<AppRoot>) -> impl IntoElement {
    let filter_count = state.convert.active_filters();

    let buttons: Vec<AnyElement> = Page::ALL
        .iter()
        .map(|&page| {
            let badge_count = if page == Page::Convert { filter_count } else { 0 };
            page_button(page, state.page == page, badge_count, p, cx).into_any_element()
        })
        .collect();

    h_flex()
        .flex_none()
        .w_full()
        .gap(px(6.))
        .px(px(14.))
        .py(px(8.))
        .border_b_1()
        .border_color(p.border)
        .children(buttons)
}

fn page_button(
    page: Page,
    active: bool,
    badge_count: usize,
    p: &Palette,
    cx: &mut Context<AppRoot>,
) -> impl IntoElement {
    let (label_color, icon_color) = if active {
        (p.text, p.accent)
    } else {
        (p.text_muted, p.text_muted)
    };
    let hover_bg = p.hover;
    let indicator = p.accent;
    let badge_bg = p.warning;
    let badge_fg = p.on_accent;

    v_flex()
        .id(page.element_id())
        .relative()
        .flex_1()
        .h(px(42.))
        .items_center()
        .justify_center()
        .gap(px(2.))
        .rounded(px(8.))
        .cursor_pointer()
        .when(active, |this| this.bg(p.raised))
        .hover(move |style| style.bg(hover_bg))
        .on_click(send::<ClickEvent>(cx, UiEvent::SelectPage(page)))
        .child(icon(page_glyph(page)).size(px(17.)).text_color(icon_color))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(label_color)
                .child(page.label()),
        )
        // Vạch nhấn ở giữa mép trên của trang đang chọn.
        .when(active, move |this| {
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(0.))
                    .right(px(0.))
                    .flex()
                    .justify_center()
                    .child(div().w(px(28.)).h(px(2.)).rounded_full().bg(indicator)),
            )
        })
        // Huy hiệu số bộ lọc đang bật.
        .when(badge_count > 0, move |this| {
            this.child(
                h_flex()
                    .absolute()
                    .top(px(1.))
                    .right(px(6.))
                    .h(px(15.))
                    .px(px(5.))
                    .gap(px(2.))
                    .rounded_full()
                    .bg(badge_bg)
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(badge_fg)
                    .child(icon(Glyph::Funnel).size(px(8.)).text_color(badge_fg))
                    .child(badge_count.to_string()),
            )
        })
}
