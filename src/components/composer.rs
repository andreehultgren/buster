use gpui::{
    Anchor, Context, Entity, FontWeight, SharedString, anchored, deferred, div, point, prelude::*,
    px, rgb, svg,
};

use crate::components::BusterApp;
use crate::components::text_input::TextInput;
use crate::theme::Theme;
use buster::protocol::ModelSummary;
use buster::state::{AccessLevel, WorkspaceState};

pub fn render_composer(
    state: &WorkspaceState,
    models: &[ModelSummary],
    model_menu_open: bool,
    input: &Entity<TextInput>,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    let access_label = state.access_level.label();
    let access_color = match state.access_level {
        AccessLevel::FullAccess => Theme::accent_access(),
        AccessLevel::AskBeforeEdits => Theme::accent_caution(),
        AccessLevel::ReadOnly => Theme::accent_readonly(),
    };
    let model_label = models
        .iter()
        .find(|model| model.id == state.active_model_id)
        .map(|model| model.name.clone())
        .unwrap_or_else(|| state.model_profile.label().to_string());
    let effort_label = state.reasoning_effort.label();
    let active_model_id = state.active_model_id.clone();
    let models_owned = models.to_vec();
    let is_active_streaming = state
        .active_messages()
        .and_then(|messages| messages.last())
        .is_some_and(|message| message.streaming);

    div()
        .w_full()
        .max_w(Theme::COMPOSER_MAX_WIDTH)
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .bg(Theme::composer_card_bg())
                .rounded(px(16.0))
                .border_1()
                .border_color(Theme::composer_card_border())
                .shadow(Theme::composer_shadow())
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(input.clone())
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("composer-access-btn")
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(|app, _event, _window, cx| {
                                            app.cycle_access_level(cx);
                                        }))
                                        .child(
                                            div()
                                                .size(px(6.0))
                                                .rounded_full()
                                                .bg(access_color),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(access_color)
                                                .child(access_label),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .relative()
                                        .child(
                                            div()
                                                .id("composer-model-btn")
                                                .px(px(7.0))
                                                .py(px(3.0))
                                                .rounded(px(6.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(4.0))
                                                .cursor_pointer()
                                                .when(model_menu_open, |button| {
                                                    button.bg(Theme::composer_control_hover())
                                                })
                                                .hover(|style| {
                                                    style.bg(Theme::composer_control_hover())
                                                })
                                                .on_click(cx.listener(|app, _event, _window, cx| {
                                                    app.toggle_model_menu(cx);
                                                }))
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .text_color(Theme::text_secondary())
                                                        .child(model_label),
                                                )
                                                .child(
                                                    svg()
                                                        .path("icons/chevron-down.svg")
                                                        .size(px(11.0))
                                                        .text_color(Theme::text_muted()),
                                                ),
                                        )
                                        .when(model_menu_open, |container| {
                                            container.child(
                                                deferred(
                                                    anchored()
                                                        .anchor(Anchor::BottomRight)
                                                        .offset(point(px(0.0), px(-34.0)))
                                                        .snap_to_window_with_margin(px(12.0))
                                                        .child(render_model_menu(
                                                            models_owned,
                                                            active_model_id,
                                                            cx,
                                                        )),
                                                )
                                                .priority(10),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id("composer-effort-btn")
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(|app, _event, _window, cx| {
                                            app.cycle_reasoning_effort(cx);
                                        }))
                                        .text_size(px(12.5))
                                        .text_color(Theme::text_muted())
                                        .child(format!("Effort: {effort_label}")),
                                )
                                .child(
                                    div()
                                        .id(if is_active_streaming {
                                            "composer-stop-btn"
                                        } else {
                                            "composer-send-btn"
                                        })
                                        .size(px(28.0))
                                        .rounded_full()
                                        .bg(if is_active_streaming {
                                            rgb(0xd45b5b).into()
                                        } else {
                                            Theme::send_button_bg()
                                        })
                                        .hover(|style| {
                                            if is_active_streaming {
                                                style.bg(rgb(0xe06c6c))
                                            } else {
                                                style.bg(Theme::send_button_bg_hover())
                                            }
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            if is_active_streaming {
                                                app.cancel_active_turn(cx);
                                            } else {
                                                app.trigger_submit(window, cx);
                                            }
                                        }))
                                        .when(is_active_streaming, |button| {
                                            button.child(
                                                div()
                                                    .size(px(9.0))
                                                    .rounded(px(2.0))
                                                    .bg(rgb(0x161616)),
                                            )
                                        })
                                        .when(!is_active_streaming, |button| {
                                            button.child(
                                            svg()
                                                .path("icons/arrow-up.svg")
                                                .size(px(15.0))
                                                .text_color(Theme::send_button_icon()),
                                            )
                                        }),
                                ),
                        ),
                ),
        )
}

fn render_model_menu(
    models: Vec<ModelSummary>,
    active_model_id: String,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    div()
        .id("composer-model-popup")
        .w(px(248.0))
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(rgb(0x222222))
        .border_1()
        .border_color(Theme::composer_card_border())
        .shadow(Theme::composer_shadow())
        .flex()
        .flex_col()
        .gap(px(2.0))
        .on_mouse_down_out(cx.listener(|app, _event, _window, cx| {
            app.close_model_menu(cx);
        }))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(Theme::text_muted())
                .child("Model"),
        )
        .children(models.into_iter().map(|model| {
            let is_selected = model.id == active_model_id;
            let model_id = model.id.clone();
            let provider_badge = match model.provider.as_str() {
                "anthropic-wif" => "Anthropic".to_string(),
                "vertex-anthropic-adc" => "Anthropic (Vertex)".to_string(),
                "openai-wif" => "OpenAI".to_string(),
                "vertex-gemini-adc" => "Vertex".to_string(),
                other => other.to_string(),
            };
            div()
                .id(SharedString::from(format!("model-option-{}", model.id)))
                .px(px(8.0))
                .py(px(7.0))
                .rounded(px(7.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(is_selected, |row| row.bg(Theme::sidebar_item_active()))
                .when(!is_selected, |row| {
                    row.hover(|style| style.bg(Theme::composer_control_hover()))
                })
                .on_click(cx.listener(move |app, _event, _window, cx| {
                    app.select_model(&model_id, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(if is_selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_selected {
                                    Theme::text_primary()
                                } else {
                                    Theme::text_secondary()
                                })
                                .child(model.name),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(Theme::text_muted())
                                .child(provider_badge),
                        ),
                )
                .when(is_selected, |row| {
                    row.child(
                        svg()
                            .path("icons/check.svg")
                            .size(px(14.0))
                            .text_color(Theme::text_primary()),
                    )
                })
        }))
}
