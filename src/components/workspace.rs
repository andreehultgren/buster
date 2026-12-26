use gpui::{
    Anchor, Context, Entity, FontWeight, SharedString, anchored, deferred, div, point, prelude::*,
    px, rgb, rgba, svg,
};

use crate::components::composer::{render_composer, render_model_menu};
use crate::components::markdown::render_markdown;
use crate::components::text_input::TextInput;
use crate::components::views::render_active_section;
use crate::components::{ActiveView, BusterApp};
use crate::theme::Theme;
use buster::protocol::TailscaleStatus;
use buster::state::{
    AccessLevel, ChatMessage, MessageRole, ProjectBlocker, ProjectPhase, ProjectSpec, SubagentKind,
    SubagentStatus, TaskMode, ToolActivity,
};

pub fn render_workspace(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let state = &app.state;
    let models = &app.models;
    let tailscale = &app.tailscale;
    let daemon_connected = app.daemon_connected;
    let model_menu_open = app.model_menu_open;
    let input = &app.composer_input;
    let project_path = state.active_project_path();
    let sidebar_open = state.sidebar_open;
    let right_panel_open = state.right_panel_open;
    let active_messages: Option<Vec<ChatMessage>> =
        state.active_messages().map(|messages| messages.to_vec());
    let active_subagent_banner = state.active_subagent().and_then(|subagent| {
        let project = state.active_project()?;
        Some((
            project.id.clone(),
            project.name.clone(),
            subagent.id.clone(),
            subagent.name.clone(),
            subagent.kind.label(),
            subagent.status,
            subagent.template_id.clone(),
        ))
    });
    let active_phase_banner = if active_subagent_banner.is_none() {
        state.active_project().map(|project| {
            let orchestrator_working = project
                .messages
                .last()
                .is_some_and(|message| message.streaming);
            let pattern_label = project.pipeline.saved_pattern_name.clone().or_else(|| {
                project.pattern_id.as_deref().and_then(|pattern_id| {
                    app.analysis_patterns
                        .iter()
                        .find(|item| item.id == pattern_id)
                        .map(|item| item.name.clone())
                })
            });
            (
                project.id.clone(),
                project.task_mode,
                project.phase,
                project.spec.as_ref().map(|spec| spec.goal.clone()),
                project.blocker.clone(),
                orchestrator_working,
                pattern_label,
                project.pipeline.analysis_pattern_saved,
                project
                    .subagents
                    .iter()
                    .map(|sub| (sub.id.clone(), sub.name.clone(), sub.status))
                    .collect::<Vec<_>>(),
            )
        })
    } else {
        None
    };
    let status_notice = state.status_notice.clone();
    let active_blocker_modal: Option<(String, ProjectBlocker)> =
        if app.active_view == ActiveView::Chat && active_subagent_banner.is_none() {
            state.active_project().and_then(|project| {
                let blocker = project.blocker.clone()?;
                if app.dismissed_blocker_ids.contains(&blocker.id) {
                    None
                } else {
                    Some((project.id.clone(), blocker))
                }
            })
        } else {
            None
        };

    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(Theme::workspace_bg())
        .flex()
        .flex_row()
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(Theme::TITLEBAR_HEIGHT)
                        .w_full()
                        .flex_none()
                        .px(px(14.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .when(!sidebar_open, |container| {
                                    container.pl(px(62.0)).child(
                                        div()
                                            .id("workspace-sidebar-open-btn")
                                            .size(px(26.0))
                                            .rounded(px(6.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                            .on_click(cx.listener(|app, _event, _window, cx| {
                                                app.toggle_sidebar(cx);
                                            }))
                                            .child(
                                                svg()
                                                    .path("icons/sidebar-left.svg")
                                                    .size(px(15.0))
                                                    .text_color(Theme::icon_default()),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("workspace-quick-switcher-btn")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(Theme::composer_card_bg())
                                        .border_1()
                                        .border_color(Theme::divider())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(|app, _event, window, cx| {
                                            app.open_command_palette(window, cx);
                                        }))
                                        .text_size(px(11.0))
                                        .text_color(Theme::text_muted())
                                        .child("⌘K"),
                                )
                                .child(
                                    div()
                                        .id("workspace-right-panel-btn")
                                        .size(px(26.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .when(right_panel_open, |button| {
                                            button.bg(Theme::sidebar_item_active())
                                        })
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(|app, _event, _window, cx| {
                                            app.toggle_right_panel(cx);
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/sidebar-right.svg")
                                                .size(px(15.0))
                                                .text_color(if right_panel_open {
                                                    Theme::icon_hover()
                                                } else {
                                                    Theme::icon_default()
                                                }),
                                        ),
                                ),
                        ),
                )
                .when_some(status_notice, |column, notice| {
                    column.child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .pb(px(4.0))
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded(px(8.0))
                                    .bg(Theme::composer_tray_bg())
                                    .border_1()
                                    .border_color(Theme::composer_tray_border())
                                    .text_size(px(12.0))
                                    .text_color(Theme::text_muted())
                                    .child(notice),
                            ),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .when_some(
                            active_subagent_banner.filter(|_| app.active_view == ActiveView::Chat),
                            |column,
                             (
                                project_id,
                                parent_name,
                                sub_id,
                                sub_name,
                                kind_label,
                                sub_status,
                                template_id,
                            )| {
                                let delete_project_id = project_id.clone();
                                let delete_sub_id = sub_id;
                                let sub_dot_color = match sub_status {
                                    SubagentStatus::Running => Theme::accent_caution(),
                                    SubagentStatus::Completed => rgb(0x5fa876).into(),
                                    SubagentStatus::Failed => rgb(0xd45b5b).into(),
                                    SubagentStatus::Idle => Theme::text_subtle(),
                                };
                                column.child(
                                    div()
                                        .w_full()
                                        .flex_none()
                                        .px(px(24.0))
                                        .py(px(8.0))
                                        .border_b_1()
                                        .border_color(Theme::divider())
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
                                                        .size(px(7.0))
                                                        .flex_none()
                                                        .rounded_full()
                                                        .bg(sub_dot_color),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(Theme::text_primary())
                                                        .child(format!("@{sub_name}")),
                                                )
                                                .when_some(template_id, |row, profile| {
                                                    row.child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.0))
                                                            .rounded(px(5.0))
                                                            .bg(Theme::sidebar_item_active())
                                                            .text_size(px(11.0))
                                                            .text_color(Theme::text_secondary())
                                                            .child(profile),
                                                    )
                                                })
                                                .when(sub_status == SubagentStatus::Running, |row| {
                                                    row.child(
                                                        div()
                                                            .px(px(7.0))
                                                            .py(px(1.0))
                                                            .rounded(px(5.0))
                                                            .bg(rgba(0xe0a45824))
                                                            .border_1()
                                                            .border_color(rgba(0xe0a45866))
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(Theme::accent_caution())
                                                            .child("Working…"),
                                                    )
                                                })
                                                .when(sub_status != SubagentStatus::Running, |row| {
                                                    row.child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.0))
                                                            .rounded(px(5.0))
                                                            .bg(Theme::sidebar_item_active())
                                                            .text_size(px(11.0))
                                                            .text_color(Theme::text_secondary())
                                                            .child(format!(
                                                                "{kind_label} · {}",
                                                                sub_status.label()
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .id("subagent-delete-header-btn")
                                                        .px(px(8.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::sidebar_item_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                app.delete_subagent(
                                                                    &delete_project_id,
                                                                    &delete_sub_id,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(rgb(0xd45b5b))
                                                        .child("Delete"),
                                                )
                                                .child(
                                                    div()
                                                        .id("subagent-back-to-project")
                                                        .px(px(9.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .bg(Theme::composer_card_bg())
                                                        .border_1()
                                                        .border_color(
                                                            Theme::composer_card_border(),
                                                        )
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(
                                                                Theme::composer_control_hover(),
                                                            )
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, window, cx| {
                                                                app.select_project(
                                                                    &project_id,
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(12.0))
                                                        .text_color(Theme::text_secondary())
                                                        .child(format!("Back to {parent_name}")),
                                                ),
                                        )
                                )
                            },
                        )
                        .when_some(
                            active_phase_banner.filter(|_| app.active_view == ActiveView::Chat),
                            |column,
                             (
                                project_id,
                                task_mode,
                                phase,
                                maybe_goal,
                                active_blocker,
                                orchestrator_working,
                                pattern_label,
                                pattern_saved,
                                subagents,
                            )| {
                                let running_subagents: Vec<String> = subagents
                                    .iter()
                                    .filter(|(_, _, status)| *status == SubagentStatus::Running)
                                    .map(|(_, name, _)| name.clone())
                                    .collect();
                                let (dot_color, subtitle, toggle_label, next_phase) = match phase {
                                    ProjectPhase::Scoping => (
                                        Theme::accent_caution(),
                                        "Define scope & safeguards".to_string(),
                                        "Skip to Build",
                                        ProjectPhase::Executing,
                                    ),
                                    ProjectPhase::Executing => (
                                        rgb(0x6fa8dc).into(),
                                        maybe_goal.unwrap_or_else(|| {
                                            "Orchestrating tasks across worker subagents"
                                                .to_string()
                                        }),
                                        "Re-scope",
                                        ProjectPhase::Scoping,
                                    ),
                                    ProjectPhase::Reviewing => (
                                        rgb(0xb48ead).into(),
                                        "Cross-model diff audit & user sign-off".to_string(),
                                        "Back to Execute",
                                        ProjectPhase::Executing,
                                    ),
                                    ProjectPhase::Stacking => (
                                        rgb(0x88c0d0).into(),
                                        "Building & verifying atomic PR stack".to_string(),
                                        "Back to Review",
                                        ProjectPhase::Reviewing,
                                    ),
                                    ProjectPhase::Publishing => (
                                        rgb(0xebcb8b).into(),
                                        "Awaiting confirmation to publish draft PRs".to_string(),
                                        "Back to Stack",
                                        ProjectPhase::Stacking,
                                    ),
                                    ProjectPhase::Completed => (
                                        rgb(0x5fa876).into(),
                                        maybe_goal.unwrap_or_else(|| {
                                            "Project completed".to_string()
                                        }),
                                        "Resume",
                                        ProjectPhase::Executing,
                                    ),
                                };
                                let mode_subtitle = match task_mode {
                                    TaskMode::FastAnswer => {
                                        "Direct answer · no scoping or verification".to_string()
                                    }
                                    TaskMode::Analysis => match (&pattern_label, pattern_saved) {
                                        (Some(name), true) => format!("Pattern saved: {name}"),
                                        (Some(name), false) => format!("Reusing pattern: {name}"),
                                        (None, _) => {
                                            "Read-only analysis · saves reusable pattern when done"
                                                .to_string()
                                        }
                                    },
                                    TaskMode::Coding => subtitle,
                                };
                                let toggle_project_id = project_id.clone();
                                let header_dot_color =
                                    if !running_subagents.is_empty() || orchestrator_working {
                                        Theme::accent_caution()
                                    } else {
                                        dot_color
                                    };
                                let live_status_pill = if !running_subagents.is_empty() {
                                    Some(format!(
                                        "Waiting on {} {}",
                                        running_subagents.len(),
                                        if running_subagents.len() == 1 {
                                            "subagent"
                                        } else {
                                            "subagents"
                                        }
                                    ))
                                } else if orchestrator_working {
                                    Some("Working...".to_string())
                                } else {
                                    None
                                };
                                column.child(
                                    div()
                                        .w_full()
                                        .flex_none()
                                        .px(px(24.0))
                                        .py(px(8.0))
                                        .border_b_1()
                                        .border_color(Theme::divider())
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(12.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(8.0))
                                                        .child(if task_mode == TaskMode::Coding {
                                                            render_phase_stepper(
                                                                phase,
                                                                header_dot_color,
                                                            )
                                                            .into_any_element()
                                                        } else {
                                                            let (pill_bg, pill_border, pill_color) =
                                                                match task_mode {
                                                                    TaskMode::FastAnswer => (
                                                                        rgba(0x5fa87624),
                                                                        rgba(0x5fa87666),
                                                                        rgb(0x7cc892),
                                                                    ),
                                                                    TaskMode::Analysis => (
                                                                        rgba(0x88c0d024),
                                                                        rgba(0x88c0d066),
                                                                        rgb(0x88c0d0),
                                                                    ),
                                                                    TaskMode::Coding => (
                                                                        rgba(0xffffff10),
                                                                        rgba(0xffffff22),
                                                                        rgb(0x9a9a9a),
                                                                    ),
                                                                };
                                                            div()
                                                                .flex_none()
                                                                .px(px(8.0))
                                                                .py(px(2.0))
                                                                .rounded(px(6.0))
                                                                .bg(pill_bg)
                                                                .border_1()
                                                                .border_color(pill_border)
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(5.0))
                                                                .child(
                                                                    div()
                                                                        .size(px(5.5))
                                                                        .rounded_full()
                                                                        .bg(if orchestrator_working
                                                                        {
                                                                            Theme::accent_caution()
                                                                        } else {
                                                                            pill_color.into()
                                                                        }),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(11.0))
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(pill_color)
                                                                        .child(task_mode.label()),
                                                                )
                                                                .into_any_element()
                                                        })
                                                        .when_some(live_status_pill, |row, pill| {
                                                            row.child(
                                                                div()
                                                                    .flex_none()
                                                                    .px(px(7.0))
                                                                    .py(px(1.0))
                                                                    .rounded(px(5.0))
                                                                    .bg(rgba(0xe0a45824))
                                                                    .border_1()
                                                                    .border_color(rgba(0xe0a45866))
                                                                    .text_size(px(11.0))
                                                                    .font_weight(
                                                                        FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        Theme::accent_caution(),
                                                                    )
                                                                    .child(pill),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .truncate()
                                                                .text_size(px(12.0))
                                                                .text_color(Theme::text_muted())
                                                                .child(mode_subtitle),
                                                        ),
                                                )
                                                .when(task_mode == TaskMode::Coding, |row| {
                                                    row.child(
                                                    div()
                                                        .id("project-phase-toggle-btn")
                                                        .flex_none()
                                                        .px(px(9.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .bg(Theme::composer_card_bg())
                                                        .border_1()
                                                        .border_color(Theme::composer_card_border())
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                app.set_project_phase(
                                                                    &toggle_project_id,
                                                                    next_phase,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(Theme::text_secondary())
                                                        .child(toggle_label),
                                                    )
                                                }),
                                        )
                                        .when_some(active_blocker, |banner, blocker| {
                                            let reopen_blocker_id = blocker.id.clone();
                                            let clear_project_id = project_id.clone();
                                            banner.child(
                                                div()
                                                    .w_full()
                                                    .px(px(10.0))
                                                    .py(px(7.0))
                                                    .rounded(px(8.0))
                                                    .bg(rgba(0xd45b5b1e))
                                                    .border_1()
                                                    .border_color(rgba(0xd45b5b88))
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(10.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(8.0))
                                                            .child(
                                                                div()
                                                                    .size(px(8.0))
                                                                    .flex_none()
                                                                    .rounded_full()
                                                                    .bg(rgb(0xd45b5b)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .truncate()
                                                                    .text_size(px(12.5))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(rgb(0xf6b0b0))
                                                                    .child(format!(
                                                                        "Blocked: {}",
                                                                        blocker.title
                                                                    )),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .child(
                                                                div()
                                                                    .id("workspace-open-blocker-btn")
                                                                    .px(px(9.0))
                                                                    .py(px(4.0))
                                                                    .rounded(px(6.0))
                                                                    .bg(rgb(0xd45b5b))
                                                                    .cursor_pointer()
                                                                    .hover(|style| {
                                                                        style.bg(rgb(0xe06c6c))
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |app,
                                                                              _event,
                                                                              window,
                                                                              cx| {
                                                                            app.reopen_blocker_popup(
                                                                                &reopen_blocker_id,
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .text_size(px(11.5))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(rgb(0x161616))
                                                                    .child("Resolve"),
                                                            )
                                                            .child(
                                                                div()
                                                                    .id("workspace-clear-blocker-btn")
                                                                    .px(px(7.0))
                                                                    .py(px(4.0))
                                                                    .rounded(px(6.0))
                                                                    .cursor_pointer()
                                                                    .hover(|style| {
                                                                        style.bg(
                                                                            rgba(0xd45b5b33),
                                                                        )
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |app,
                                                                              _event,
                                                                              _window,
                                                                              cx| {
                                                                            app.clear_project_blocker(
                                                                                &clear_project_id,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .text_size(px(11.5))
                                                                    .text_color(rgb(0xf48c8c))
                                                                    .child("×"),
                                                            ),
                                                    ),
                                            )
                                        })
                                        .when(!subagents.is_empty(), |banner| {
                                            banner.child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .flex_row()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .children(subagents.into_iter().map(
                                                        |(sub_id, sub_name, sub_status)| {
                                                            let click_project_id =
                                                                project_id.clone();
                                                            let click_sub_id = sub_id.clone();
                                                            let sub_dot_color = match sub_status {
                                                                SubagentStatus::Running => {
                                                                    Theme::accent_caution()
                                                                }
                                                                SubagentStatus::Completed => {
                                                                    rgb(0x5fa876).into()
                                                                }
                                                                SubagentStatus::Failed => {
                                                                    rgb(0xd45b5b).into()
                                                                }
                                                                SubagentStatus::Idle => {
                                                                    Theme::text_subtle()
                                                                }
                                                            };
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "orchestrator-sub-chip-{sub_id}"
                                                                )))
                                                                .px(px(8.0))
                                                                .py(px(3.0))
                                                                .rounded(px(6.0))
                                                                .bg(Theme::composer_card_bg())
                                                                .border_1()
                                                                .border_color(
                                                                    Theme::composer_card_border(),
                                                                )
                                                                .cursor_pointer()
                                                                .hover(|style| {
                                                                    style.bg(
                                                                        Theme::composer_control_hover(),
                                                                    )
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |app,
                                                                          _event,
                                                                          window,
                                                                          cx| {
                                                                        app.select_subagent(
                                                                            &click_project_id,
                                                                            &click_sub_id,
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(5.0))
                                                                .child(
                                                                    div()
                                                                        .size(px(6.0))
                                                                        .rounded_full()
                                                                        .bg(sub_dot_color),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(11.0))
                                                                        .text_color(
                                                                            Theme::text_secondary(),
                                                                        )
                                                                        .child(sub_name),
                                                                )
                                                        },
                                                    )),
                                            )
                                        }),
                                )
                            },
                        )
                        .child(match app.active_view {
                            ActiveView::Chat => match active_messages {
                                None => render_task_creator(app, cx).into_any_element(),
                                Some(messages) => {
                                    render_message_thread(app, messages, cx).into_any_element()
                                }
                            },
                            ActiveView::Github
                            | ActiveView::Tickets
                            | ActiveView::Brain
                            | ActiveView::Settings => {
                                render_active_section(app, cx).into_any_element()
                            }
                        }),
                )
                .when(
                    app.active_view == ActiveView::Chat && state.active_project_id.is_some(),
                    |column| {
                    column.child(
                    div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .justify_center()
                        .px(px(24.0))
                        .pb(px(20.0))
                        .child(render_composer(
                            state,
                            models,
                            model_menu_open,
                            input,
                            cx,
                        )),
                    )
                },
                )
                .when_some(active_blocker_modal, |column, (modal_project_id, blocker)| {
                    column.child(render_blocker_modal(
                        modal_project_id,
                        blocker,
                        &app.blocker_input,
                        &app.blocker_question_inputs,
                        cx,
                    ))
                }),
        )
        .when(right_panel_open, |row| {
            row.child(render_right_panel(
                app,
                tailscale,
                daemon_connected,
                project_path,
                cx,
            ))
        })
}

fn render_task_creator(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let selected_mode = app.new_task_mode;
    let repos = app.state.repos.clone();
    let active_repo_id = app.state.active_repo_id.clone();
    let patterns = app.analysis_patterns.clone();
    let selected_pattern_id = app.new_task_pattern_id.clone();
    let selected_pattern_trigger = selected_pattern_id.as_deref().and_then(|pattern_id| {
        patterns
            .iter()
            .find(|item| item.id == pattern_id)
            .map(|item| item.trigger.clone())
    });
    let models = app.models.clone();
    let active_model_id = app.state.active_model_id.clone();
    let model_label = models
        .iter()
        .find(|model| model.id == active_model_id)
        .map(|model| model.name.clone())
        .unwrap_or_else(|| app.state.model_profile.label().to_string());
    let effort_label = app.state.reasoning_effort.label();
    let access_label = app.state.access_level.label();
    let access_color = match app.state.access_level {
        AccessLevel::FullAccess => Theme::accent_access(),
        AccessLevel::AskBeforeEdits => Theme::accent_caution(),
        AccessLevel::ReadOnly => Theme::accent_readonly(),
    };
    let model_menu_open = app.model_menu_open;
    let mode_options = [
        (
            TaskMode::FastAnswer,
            "Fast answer",
            "Quick direct answer, no checks or worktree",
            rgb(0x5fa876),
            rgba(0x5fa87618),
            rgba(0x5fa87688),
        ),
        (
            TaskMode::Analysis,
            "Analysis",
            "Investigate & save a reusable skill/pattern",
            rgb(0x88c0d0),
            rgba(0x88c0d018),
            rgba(0x88c0d088),
        ),
        (
            TaskMode::Coding,
            "Coding",
            "Scope, subagents, Dragonfly review & PR",
            rgb(0x6fa8dc),
            rgba(0x6fa8dc18),
            rgba(0x6fa8dc88),
        ),
    ];

    div()
        .id("task-creator-scroll")
        .size_full()
        .overflow_y_scroll()
        .px(px(28.0))
        .py(px(32.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(680.0))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .size(px(24.0))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(Theme::logo_stroke()),
                                )
                                .child(
                                    div()
                                        .text_size(px(20.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::text_primary())
                                        .child("New Task"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .children(repos.into_iter().map(|repo| {
                                    let is_selected = repo.id == active_repo_id;
                                    let click_repo_id = repo.id.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "task-creator-repo-{}",
                                            repo.id
                                        )))
                                        .px(px(10.0))
                                        .py(px(4.0))
                                        .rounded(px(7.0))
                                        .border_1()
                                        .border_color(if is_selected {
                                            Theme::composer_card_border()
                                        } else {
                                            Theme::divider()
                                        })
                                        .bg(if is_selected {
                                            Theme::sidebar_item_active()
                                        } else {
                                            Theme::composer_card_bg()
                                        })
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            app.select_repo(&click_repo_id, window, cx);
                                        }))
                                        .text_size(px(12.0))
                                        .font_weight(if is_selected {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_selected {
                                            Theme::text_primary()
                                        } else {
                                            Theme::text_muted()
                                        })
                                        .child(repo.name)
                                })),
                        ),
                )
                .child(div().w_full().flex().flex_row().gap(px(10.0)).children(
                    mode_options.into_iter().map(
                        |(mode, title, subtitle, dot_color, active_bg, active_border)| {
                            let is_selected = selected_mode == mode;
                            div()
                                .id(SharedString::from(format!(
                                    "task-mode-card-{}",
                                    mode.short_label().to_lowercase()
                                )))
                                .flex_1()
                                .min_w_0()
                                .px(px(14.0))
                                .py(px(12.0))
                                .rounded(px(12.0))
                                .border_1()
                                .border_color(if is_selected {
                                    active_border.into()
                                } else {
                                    Theme::divider()
                                })
                                .bg(if is_selected {
                                    active_bg.into()
                                } else {
                                    Theme::composer_card_bg()
                                })
                                .cursor_pointer()
                                .hover(|style| {
                                    if is_selected {
                                        style
                                    } else {
                                        style.bg(Theme::sidebar_item_hover())
                                    }
                                })
                                .on_click(cx.listener(move |app, _event, window, cx| {
                                    app.set_new_task_mode(mode, window, cx);
                                }))
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(div().size(px(7.0)).rounded_full().bg(dot_color))
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_selected {
                                                    Theme::text_primary()
                                                } else {
                                                    Theme::text_secondary()
                                                })
                                                .child(title),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .line_height(px(16.0))
                                        .text_color(Theme::text_muted())
                                        .child(subtitle),
                                )
                        },
                    ),
                ))
                .when(selected_mode == TaskMode::Analysis, |container| {
                    container.child(
                        div()
                            .w_full()
                            .px(px(14.0))
                            .py(px(11.0))
                            .rounded(px(12.0))
                            .bg(Theme::composer_card_bg())
                            .border_1()
                            .border_color(Theme::divider())
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(Theme::text_secondary())
                                            .child("Reusable pattern"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(Theme::text_subtle())
                                            .child(if patterns.is_empty() {
                                                "Saved automatically when analysis finishes"
                                            } else {
                                                "Pick a saved skill or start a new one"
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("analysis-pattern-new")
                                            .px(px(9.0))
                                            .py(px(4.0))
                                            .rounded(px(7.0))
                                            .border_1()
                                            .border_color(if selected_pattern_id.is_none() {
                                                rgba(0x88c0d088).into()
                                            } else {
                                                Theme::divider()
                                            })
                                            .bg(if selected_pattern_id.is_none() {
                                                rgba(0x88c0d022).into()
                                            } else {
                                                Theme::workspace_bg()
                                            })
                                            .cursor_pointer()
                                            .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                            .on_click(cx.listener(|app, _event, _window, cx| {
                                                app.select_new_task_pattern(None, cx);
                                            }))
                                            .text_size(px(11.5))
                                            .text_color(if selected_pattern_id.is_none() {
                                                Theme::text_primary()
                                            } else {
                                                Theme::text_muted()
                                            })
                                            .child("New pattern"),
                                    )
                                    .children(patterns.into_iter().map(|pattern| {
                                        let is_selected = selected_pattern_id.as_deref()
                                            == Some(pattern.id.as_str());
                                        let select_id = pattern.id.clone();
                                        let delete_id = pattern.id.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "analysis-pattern-chip-{}",
                                                pattern.id
                                            )))
                                            .pl(px(9.0))
                                            .pr(px(5.0))
                                            .py(px(4.0))
                                            .rounded(px(7.0))
                                            .border_1()
                                            .border_color(if is_selected {
                                                rgba(0x88c0d088).into()
                                            } else {
                                                Theme::divider()
                                            })
                                            .bg(if is_selected {
                                                rgba(0x88c0d022).into()
                                            } else {
                                                Theme::workspace_bg()
                                            })
                                            .cursor_pointer()
                                            .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                            .on_click(cx.listener(
                                                move |app, _event, _window, cx| {
                                                    app.select_new_task_pattern(
                                                        Some(select_id.clone()),
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(if is_selected {
                                                        Theme::text_primary()
                                                    } else {
                                                        Theme::text_secondary()
                                                    })
                                                    .child(pattern.name),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "delete-pattern-{}",
                                                        pattern.id
                                                    )))
                                                    .px(px(4.0))
                                                    .rounded(px(4.0))
                                                    .cursor_pointer()
                                                    .hover(|style| style.bg(rgba(0xd45b5b33)))
                                                    .on_click(cx.listener(
                                                        move |app, _event, _window, cx| {
                                                            cx.stop_propagation();
                                                            app.delete_analysis_pattern(
                                                                &delete_id, cx,
                                                            );
                                                        },
                                                    ))
                                                    .text_size(px(11.0))
                                                    .text_color(Theme::text_subtle())
                                                    .child("×"),
                                            )
                                    })),
                            )
                            .when_some(selected_pattern_trigger, |box_div, trigger| {
                                box_div.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(0x88c0d0))
                                        .child(format!("Skill: {trigger}")),
                                )
                            }),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .rounded(px(14.0))
                        .bg(Theme::composer_card_bg())
                        .border_1()
                        .border_color(Theme::composer_card_border())
                        .shadow(Theme::composer_shadow())
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .px(px(14.0))
                                .py(px(9.0))
                                .border_b_1()
                                .border_color(Theme::divider())
                                .child(app.new_task_title_input.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_h(px(88.0))
                                .px(px(14.0))
                                .py(px(12.0))
                                .child(app.new_task_prompt_input.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .px(px(12.0))
                                .py(px(9.0))
                                .border_t_1()
                                .border_color(Theme::divider())
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .when(selected_mode == TaskMode::Coding, |row| {
                                            row.child(
                                                div()
                                                    .id("task-creator-access-btn")
                                                    .px(px(7.0))
                                                    .py(px(3.0))
                                                    .rounded(px(6.0))
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .cursor_pointer()
                                                    .hover(|style| {
                                                        style.bg(Theme::composer_control_hover())
                                                    })
                                                    .on_click(cx.listener(
                                                        |app, _event, _window, cx| {
                                                            app.cycle_access_level(cx);
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .size(px(6.0))
                                                            .rounded_full()
                                                            .bg(access_color),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .text_color(access_color)
                                                            .child(access_label),
                                                    ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .relative()
                                                .child(
                                                    div()
                                                        .id("task-creator-model-btn")
                                                        .px(px(8.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .cursor_pointer()
                                                        .when(model_menu_open, |button| {
                                                            button
                                                                .bg(Theme::composer_control_hover())
                                                        })
                                                        .hover(|style| {
                                                            style
                                                                .bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            |app, _event, _window, cx| {
                                                                app.toggle_model_menu(cx);
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(px(12.5))
                                                                .text_color(Theme::text_secondary())
                                                                .child(model_label),
                                                        )
                                                        .child(
                                                            svg()
                                                                .path("icons/chevron-down.svg")
                                                                .size(px(12.0))
                                                                .text_color(Theme::icon_default()),
                                                        ),
                                                )
                                                .when(model_menu_open, |container| {
                                                    container.child(
                                                        deferred(
                                                            anchored()
                                                                .anchor(Anchor::BottomLeft)
                                                                .offset(point(px(0.0), px(-36.0)))
                                                                .snap_to_window_with_margin(px(
                                                                    12.0,
                                                                ))
                                                                .child(render_model_menu(
                                                                    models.clone(),
                                                                    active_model_id.clone(),
                                                                    cx,
                                                                )),
                                                        )
                                                        .priority(10),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .id("task-creator-effort-btn")
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .cursor_pointer()
                                                .hover(|style| {
                                                    style.bg(Theme::composer_control_hover())
                                                })
                                                .on_click(cx.listener(
                                                    |app, _event, _window, cx| {
                                                        app.cycle_reasoning_effort(cx);
                                                    },
                                                ))
                                                .text_size(px(12.5))
                                                .text_color(Theme::text_muted())
                                                .child(effort_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("task-creator-submit-btn")
                                        .px(px(14.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(Theme::text_primary())
                                        .cursor_pointer()
                                        .hover(|style| style.opacity(0.9))
                                        .on_click(cx.listener(|app, _event, window, cx| {
                                            app.trigger_submit_new_task(window, cx);
                                        }))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0x141414))
                                        .child(selected_mode.cta_label()),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.5))
                        .text_color(Theme::text_subtle())
                        .child(selected_mode.description())
                        .child("Enter to start  ·  ⌘K to jump"),
                ),
        )
}

fn render_phase_stepper(current: ProjectPhase, active_dot_color: gpui::Hsla) -> impl IntoElement {
    const STEPS: [(ProjectPhase, &str); 6] = [
        (ProjectPhase::Scoping, "Scope"),
        (ProjectPhase::Executing, "Build"),
        (ProjectPhase::Reviewing, "Review"),
        (ProjectPhase::Stacking, "Stack"),
        (ProjectPhase::Publishing, "Publish"),
        (ProjectPhase::Completed, "Done"),
    ];
    let current_index = current.step_index();
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .children(STEPS.into_iter().enumerate().map(|(index, (_, label))| {
            let is_current = index == current_index;
            let is_done = index < current_index;
            div()
                .px(px(if is_current { 7.0 } else { 4.0 }))
                .py(px(1.5))
                .rounded(px(5.0))
                .when(is_current, |pill| pill.bg(Theme::sidebar_item_active()))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .when(is_current, |pill| {
                    pill.child(div().size(px(6.0)).rounded_full().bg(active_dot_color))
                })
                .when(is_done, |pill| {
                    pill.child(div().size(px(5.0)).rounded_full().bg(rgb(0x5fa876)))
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(if is_current {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_current {
                            Theme::text_primary()
                        } else if is_done {
                            Theme::text_secondary()
                        } else {
                            Theme::text_subtle()
                        })
                        .child(label),
                )
        }))
}
fn render_message_thread(
    app: &BusterApp,
    messages: Vec<ChatMessage>,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    let thread_scope = format!(
        "{}:{}",
        app.state.active_project_id.as_deref().unwrap_or("none"),
        app.state.active_subagent_id.as_deref().unwrap_or("main")
    );
    let expanded_tools = app.expanded_tool_groups.clone();
    let expanded_thinking = app.expanded_thinking_groups.clone();
    let active_project_id = app.state.active_project_id.clone();
    let viewing_orchestrator = app.state.active_subagent_id.is_none();
    let running_subagents: Vec<(String, String)> = if viewing_orchestrator {
        app.state
            .active_project()
            .map(|project| {
                project
                    .subagents
                    .iter()
                    .filter(|sub| sub.status == SubagentStatus::Running)
                    .map(|sub| (sub.id.clone(), sub.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    div()
        .id("chat-message-scroll")
        .size_full()
        .min_w_0()
        .overflow_y_scroll()
        .child(
            div()
                .w_full()
                .min_w_0()
                .px(px(24.0))
                .py(px(16.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(Theme::COMPOSER_MAX_WIDTH)
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(16.0))
                        .children(messages.into_iter().enumerate().map(|(index, message)| {
                            let group_key = format!("{thread_scope}:{index}");
                            match message.role {
                            MessageRole::User => div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .justify_end()
                                .child(
                                    div()
                                        .max_w(px(540.0))
                                        .min_w_0()
                                        .px(px(14.0))
                                        .py(px(10.0))
                                        .rounded(px(14.0))
                                        .bg(Theme::user_bubble_bg())
                                        .border_1()
                                        .border_color(Theme::composer_tray_border())
                                        .text_size(px(14.0))
                                        .line_height(px(21.0))
                                        .text_color(Theme::text_primary())
                                        .child(message.body),
                                )
                                .into_any_element(),
                            MessageRole::Assistant => {
                                let tools_expanded = expanded_tools.contains(&group_key);
                                let has_thinking = !message.thinking.trim().is_empty();
                                let is_thinking_live = message.streaming && message.body.is_empty();
                                let show_thinking_row = has_thinking || is_thinking_live;
                                let thinking_expanded = if is_thinking_live && has_thinking {
                                    !expanded_thinking.contains(&group_key)
                                } else {
                                    expanded_thinking.contains(&group_key)
                                };
                                let thinking_key = group_key.clone();
                                let tools_key = group_key.clone();
                                let tool_count = message.tool_calls.len();
                                let running_tool = message
                                    .tool_calls
                                    .iter()
                                    .rev()
                                    .find(|call| !call.completed)
                                    .map(|call| call.name.clone());
                                let any_tool_error =
                                    message.tool_calls.iter().any(|call| call.is_error);
                                let tools_dot_color = if running_tool.is_some() {
                                    Theme::accent_caution()
                                } else if any_tool_error {
                                    rgb(0xd45b5b).into()
                                } else {
                                    rgb(0x5fa876).into()
                                };
                                let tools_label = if let Some(ref active_name) = running_tool {
                                    format!(
                                        "Running {active_name} · {} {} called",
                                        tool_count,
                                        if tool_count == 1 { "tool" } else { "tools" }
                                    )
                                } else {
                                    format!(
                                        "{} {} called",
                                        tool_count,
                                        if tool_count == 1 { "tool" } else { "tools" }
                                    )
                                };
                                let thinking_label = if is_thinking_live {
                                    "Thinking..."
                                } else {
                                    "Thought process"
                                };

                                let live_sub_chips: Vec<_> = if message.streaming {
                                    running_subagents
                                        .iter()
                                        .filter_map(|(sub_id, sub_name)| {
                                            let click_proj = active_project_id.clone()?;
                                            let click_sub = sub_id.clone();
                                            let label = sub_name.clone();
                                            Some(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "live-wait-sub-{index}-{sub_id}"
                                                    )))
                                                    .px(px(8.0))
                                                    .py(px(3.0))
                                                    .rounded(px(999.0))
                                                    .bg(Theme::sidebar_item_active())
                                                    .cursor_pointer()
                                                    .hover(|style| {
                                                        style.bg(Theme::composer_control_hover())
                                                    })
                                                    .on_click(cx.listener(
                                                        move |app, _event, window, cx| {
                                                            app.select_subagent(
                                                                &click_proj,
                                                                &click_sub,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .text_size(px(11.5))
                                                    .text_color(Theme::text_secondary())
                                                    .child(label),
                                            )
                                        })
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                let copy_action_row = if !message.streaming
                                    && !message.body.trim().is_empty()
                                {
                                    let copy_body = message.body.clone();
                                    Some(
                                        div()
                                            .pt(px(2.0))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .opacity(0.0)
                                            .group_hover(
                                                SharedString::from(format!(
                                                    "assistant-msg-{index}"
                                                )),
                                                |style| style.opacity(1.0),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "copy-msg-{index}"
                                                    )))
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded(px(5.0))
                                                    .cursor_pointer()
                                                    .hover(|style| {
                                                        style.bg(Theme::sidebar_item_hover())
                                                    })
                                                    .on_click(cx.listener(
                                                        move |app, _event, _window, cx| {
                                                            app.copy_text_to_clipboard(
                                                                &copy_body,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .text_size(px(11.0))
                                                    .text_color(Theme::text_subtle())
                                                    .child("Copy"),
                                            ),
                                    )
                                } else {
                                    None
                                };
                                div()
                                    .group(SharedString::from(format!("assistant-msg-{index}")))
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_start()
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .mt(px(4.0))
                                            .size(px(18.0))
                                            .flex_none()
                                            .rounded_full()
                                            .border_2()
                                            .border_color(Theme::logo_stroke()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(8.0))
                                            .when(show_thinking_row, |column| {
                                                let thinking_body = message.thinking.trim().to_string();
                                                let toggle_key = thinking_key.clone();
                                                column.child(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "thinking-toggle-{index}"
                                                                )))
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(6.0))
                                                                .when(has_thinking, |row| {
                                                                    row.cursor_pointer().on_click(
                                                                        cx.listener(
                                                                            move |app,
                                                                                  _event,
                                                                                  _window,
                                                                                  cx| {
                                                                                app.toggle_thinking_group(
                                                                                    &toggle_key,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ),
                                                                    )
                                                                })
                                                                .child(
                                                                    div()
                                                                        .size(px(6.0))
                                                                        .rounded_full()
                                                                        .bg(if is_thinking_live {
                                                                            Theme::accent_caution()
                                                                        } else {
                                                                            Theme::text_subtle()
                                                                        }),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(12.5))
                                                                       .italic()
                                                                        .text_color(
                                                                            Theme::text_muted(),
                                                                        )
                                                                        .child(thinking_label),
                                                                )
                                                                .when(has_thinking, |row| {
                                                                    row.child(
                                                                        svg()
                                                                            .path(
                                                                                if thinking_expanded
                                                                                {
                                                                                    "icons/chevron-down.svg"
                                                                                } else {
                                                                                    "icons/chevron-right.svg"
                                                                                },
                                                                            )
                                                                            .size(px(11.0))
                                                                            .text_color(
                                                                                Theme::text_subtle(
                                                                                ),
                                                                            ),
                                                                    )
                                                                }),
                                                        )
                                                        .when(
                                                            has_thinking && thinking_expanded,
                                                            |block| {
                                                                block.child(
                                                                    div()
                                                                        .w_full()
                                                                        .min_w_0()
                                                                        .pl(px(10.0))
                                                                        .py(px(4.0))
                                                                        .border_l_2()
                                                                        .border_color(
                                                                            Theme::divider(),
                                                                        )
                                                                        .text_size(px(12.5))
                                                                        .line_height(px(18.0))
                                                                       .italic()
                                                                        .text_color(
                                                                            Theme::text_muted(),
                                                                        )
                                                                        .child(thinking_body),
                                                                )
                                                            },
                                                        ),
                                                )
                                            })
                                            .when(!message.tool_calls.is_empty(), |column| {
                                                let toggle_key = tools_key.clone();
                                                column.child(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "tools-summary-{index}"
                                                                )))
                                                                .px(px(10.0))
                                                                .py(px(6.0))
                                                                .rounded(px(8.0))
                                                                .bg(Theme::composer_tray_bg())
                                                                .border_1()
                                                                .border_color(
                                                                    Theme::composer_tray_border(),
                                                                )
                                                                .cursor_pointer()
                                                                .hover(|style| {
                                                                    style.bg(
                                                                        Theme::sidebar_item_hover(),
                                                                    )
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |app,
                                                                          _event,
                                                                          _window,
                                                                          cx| {
                                                                        app.toggle_tool_group(
                                                                            &toggle_key,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap(px(8.0))
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .flex_row()
                                                                        .items_center()
                                                                        .gap(px(8.0))
                                                                        .child(
                                                                            div()
                                                                                .size(px(7.0))
                                                                                .rounded_full()
                                                                                .bg(tools_dot_color),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_size(px(12.5))
                                                                                .text_color(
                                                                                    Theme::text_secondary(
                                                                                    ),
                                                                                )
                                                                                .child(tools_label),
                                                                        ),
                                                                )
                                                                .child(
                                                                    svg()
                                                                        .path(if tools_expanded {
                                                                            "icons/chevron-down.svg"
                                                                        } else {
                                                                            "icons/chevron-right.svg"
                                                                        })
                                                                        .size(px(12.0))
                                                                        .text_color(
                                                                            Theme::text_muted(),
                                                                        ),
                                                                ),
                                                        )
                                                        .when(tools_expanded, |list| {
                                                            list.child(
                                                                div()
                                                                    .w_full()
                                                                    .min_w_0()
                                                                    .pl(px(8.0))
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap(px(6.0))
                                                                    .children(
                                                                        message
                                                                            .tool_calls
                                                                            .into_iter()
                                                                            .map(render_tool_activity),
                                                                    ),
                                                            )
                                                        }),
                                                )
                                            })
                                            .when(!message.body.is_empty(), |column| {
                                                column.child(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .child(render_markdown(&message.body)),
                                                )
                                            })
                                            .when_some(copy_action_row, |column, row| {
                                                column.child(row)
                                            })
                                            .when(message.streaming, |column| {
                                                let live_label = if !running_subagents.is_empty() {
                                                    format!(
                                                        "Waiting on {} {}...",
                                                        running_subagents.len(),
                                                        if running_subagents.len() == 1 {
                                                            "subagent"
                                                        } else {
                                                            "subagents"
                                                        }
                                                    )
                                                } else if let Some(active_tool) =
                                                    running_tool.clone()
                                                {
                                                    format!("Running {active_tool}...")
                                                } else if message.body.is_empty() {
                                                    "Thinking...".to_string()
                                                } else {
                                                    "Working...".to_string()
                                                };
                                                column.child(
                                                    div()
                                                        .pt(px(2.0))
                                                        .flex()
                                                        .flex_row()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .px(px(8.0))
                                                                .py(px(3.0))
                                                                .rounded(px(999.0))
                                                                .bg(rgba(0xe0a4581e))
                                                                .border_1()
                                                                .border_color(rgba(0xe0a45855))
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(6.0))
                                                                .child(
                                                                    div()
                                                                        .size(px(6.0))
                                                                        .rounded_full()
                                                                        .bg(Theme::accent_caution()),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_size(px(11.5))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(
                                                                            Theme::accent_caution(),
                                                                        )
                                                                        .child(live_label),
                                                                ),
                                                        )
                                                        .children(live_sub_chips),
                                                )
                                            }),
                                    )
                                    .into_any_element()
                            }
                        }})),
                ),
        )
}

fn render_tool_activity(activity: ToolActivity) -> impl IntoElement {
    let status_color = if !activity.completed {
        Theme::accent_caution()
    } else if activity.is_error {
        rgb(0xd45b5b).into()
    } else {
        rgb(0x5fa876).into()
    };
    let preview = preview_tool_output(&activity.output);

    div()
        .w_full()
        .min_w_0()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(Theme::composer_tray_bg())
        .border_1()
        .border_color(Theme::composer_tray_border())
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().size(px(7.0)).rounded_full().bg(status_color))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Theme::text_primary())
                        .child(activity.name),
                )
                .child(
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(Theme::text_muted())
                        .child(activity.summary),
                ),
        )
        .when(!preview.is_empty(), |card| {
            card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(if activity.is_error {
                        rgb(0xd98a8a).into()
                    } else {
                        Theme::text_subtle()
                    })
                    .child(preview),
            )
        })
}

fn preview_tool_output(output: &str) -> String {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = trimmed.lines().take(4).collect();
    let mut preview = lines.join("\n");
    if trimmed.lines().count() > 4 || preview.chars().count() > 260 {
        preview = preview.chars().take(260).collect();
        preview.push_str("...");
    }
    preview
}

fn render_right_panel(
    app: &BusterApp,
    tailscale: &TailscaleStatus,
    daemon_connected: bool,
    project_path: String,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    let state = &app.state;
    let active_project = state.active_project().cloned();
    let active_subagent_id = state.active_subagent_id.clone();
    let allowed_summary = if tailscale.allowed_logins.is_empty() {
        "Local token only".to_string()
    } else {
        tailscale.allowed_logins.join(", ")
    };
    let remote_state = if !daemon_connected {
        "Daemon connecting...".to_string()
    } else if tailscale.running {
        format!(
            "Tailscale Running ({})",
            tailscale.tailscale_ipv4.as_deref().unwrap_or("no IP")
        )
    } else {
        format!("Tailscale {} (loopback only)", tailscale.backend_state)
    };
    let bind_summary = if tailscale.bound_addresses.is_empty() {
        "127.0.0.1:7842".to_string()
    } else {
        tailscale.bound_addresses.join(", ")
    };

    div()
        .id("right-inspector-scroll")
        .w(Theme::RIGHT_PANEL_WIDTH)
        .flex_none()
        .h_full()
        .overflow_y_scroll()
        .bg(Theme::right_panel_bg())
        .border_l_1()
        .border_color(Theme::divider())
        .flex()
        .flex_col()
        .px(px(16.0))
        .pt(px(48.0))
        .pb(px(20.0))
        .gap(px(14.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text_primary())
                .child("Workspace"),
        )
        .child(inspector_row("Project", state.active_project_name()))
        .child(inspector_row("Directory", project_path))
        .when_some(
            active_project
                .as_ref()
                .and_then(|project| project.worktree_branch.clone()),
            |panel, branch| panel.child(inspector_row("Worktree Branch", branch)),
        )
        .child(inspector_row("Runtime", state.runtime_label.clone()))
        .child(inspector_row(
            "Permissions",
            state.access_level.label().to_string(),
        ))
        .child(inspector_row("Harness", "Buster (pi baseline)".to_string()))
        .child(inspector_row(
            "Reasoning",
            state.reasoning_effort.label().to_string(),
        ))
        .when_some(active_project, |panel, project| {
            let existing_groups = state.groups_for_repo(&project.repo_id);
            let current_group = project.group.clone();
            let project_spec = project.spec.clone();
            let archive_id = project.id.clone();
            let delete_id = project.id.clone();
            let is_archived = project.archived;
            let clear_project_id = project.id.clone();
            let pipeline_snapshot = project.pipeline.clone();
            let task_mode = project.task_mode;
            let pattern_label = project.pipeline.saved_pattern_name.clone().or_else(|| {
                project.pattern_id.as_deref().and_then(|pattern_id| {
                    app.analysis_patterns
                        .iter()
                        .find(|item| item.id == pattern_id)
                        .map(|item| item.name.clone())
                })
            });
            let has_temp = project
                .subagents
                .iter()
                .any(|sub| sub.kind == SubagentKind::Temporary);
            panel
                .child(inspector_row("Mode", task_mode.label().to_string()))
                .when(task_mode == TaskMode::Analysis, |section| {
                    section.child(inspector_row(
                        "Pattern",
                        pattern_label.unwrap_or_else(|| "Pending capture".to_string()),
                    ))
                })
                .when(task_mode == TaskMode::Coding, |section| {
                    section.child(render_pipeline_gates_inspector(pipeline_snapshot))
                })
                .when_some(project_spec, |section, spec| {
                    section.child(render_spec_inspector(spec))
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("inspector-archive-project-btn")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::composer_card_border())
                                .flex()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::composer_control_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    app.set_project_archived(&archive_id, !is_archived, cx);
                                }))
                                .text_size(px(11.5))
                                .text_color(Theme::text_secondary())
                                .child(if is_archived { "Restore" } else { "Archive" }),
                        )
                        .child(
                            div()
                                .id("inspector-delete-project-btn")
                                .flex_1()
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(rgb(0x2b1b1b))
                                .border_1()
                                .border_color(rgb(0x5a2d2d))
                                .flex()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(0x3a2222)))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    app.delete_project(&delete_id, cx);
                                }))
                                .text_size(px(11.5))
                                .text_color(rgb(0xe8a0a0))
                                .child("Delete"),
                        ),
                )
                .child(
                    div()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(Theme::divider())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::text_primary())
                                        .child("Group"),
                                )
                                .when_some(current_group.clone(), |header, group_name| {
                                    header.child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(Theme::text_muted())
                                            .child(group_name),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::composer_card_border())
                                .child(app.group_input.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("set-project-group-btn")
                                        .flex_1()
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(Theme::composer_card_bg())
                                        .border_1()
                                        .border_color(Theme::composer_card_border())
                                        .flex()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(|app, _event, window, cx| {
                                            app.trigger_set_project_group(window, cx);
                                        }))
                                        .text_size(px(11.5))
                                        .text_color(Theme::text_secondary())
                                        .child("Set group"),
                                )
                                .when(current_group.is_some(), |row| {
                                    row.child(
                                        div()
                                            .id("clear-project-group-btn")
                                            .px(px(10.0))
                                            .py(px(5.0))
                                            .rounded(px(7.0))
                                            .bg(Theme::composer_card_bg())
                                            .border_1()
                                            .border_color(Theme::composer_card_border())
                                            .flex()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|style| {
                                                style.bg(Theme::composer_control_hover())
                                            })
                                            .on_click(cx.listener(|app, _event, _window, cx| {
                                                app.set_active_project_group(None, cx);
                                            }))
                                            .text_size(px(11.5))
                                            .text_color(Theme::text_muted())
                                            .child("Ungroup"),
                                    )
                                }),
                        )
                        .when(!existing_groups.is_empty(), |section| {
                            section.child(
                                div().flex().flex_row().flex_wrap().gap(px(5.0)).children(
                                    existing_groups.into_iter().map(|group_name| {
                                        let is_current =
                                            current_group.as_deref() == Some(group_name.as_str());
                                        let pick_name = group_name.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "pick-group-{group_name}"
                                            )))
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded(px(6.0))
                                            .cursor_pointer()
                                            .when(is_current, |pill| {
                                                pill.bg(Theme::sidebar_item_active())
                                            })
                                            .when(!is_current, |pill| {
                                                pill.bg(Theme::composer_tray_bg()).hover(|style| {
                                                    style.bg(Theme::composer_control_hover())
                                                })
                                            })
                                            .on_click(cx.listener(
                                                move |app, _event, _window, cx| {
                                                    app.set_active_project_group(
                                                        Some(pick_name.clone()),
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .text_size(px(11.5))
                                            .text_color(Theme::text_secondary())
                                            .child(group_name)
                                    }),
                                ),
                            )
                        }),
                )
                .child(
                    div()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(Theme::divider())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::text_primary())
                                        .child(format!("Subagents ({})", project.subagents.len())),
                                )
                                .when(has_temp, |header| {
                                    header.child(
                                        div()
                                            .id("clear-temp-subagents-btn")
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .cursor_pointer()
                                            .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                            .on_click(cx.listener(
                                                move |app, _event, _window, cx| {
                                                    app.clear_temporary_subagents(
                                                        &clear_project_id,
                                                        cx,
                                                    );
                                                },
                                            ))
                                            .text_size(px(11.0))
                                            .text_color(Theme::text_muted())
                                            .child("Clear temp"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::composer_card_border())
                                .child(app.subagent_name_input.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("add-perm-subagent-btn")
                                        .flex_1()
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(Theme::composer_card_bg())
                                        .border_1()
                                        .border_color(Theme::composer_card_border())
                                        .flex()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(|app, _event, window, cx| {
                                            app.trigger_create_subagent(
                                                SubagentKind::Permanent,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .text_size(px(11.5))
                                        .text_color(Theme::text_secondary())
                                        .child("+ Permanent"),
                                )
                                .child(
                                    div()
                                        .id("add-temp-subagent-btn")
                                        .flex_1()
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(Theme::composer_card_bg())
                                        .border_1()
                                        .border_color(Theme::composer_card_border())
                                        .flex()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(|app, _event, window, cx| {
                                            app.trigger_create_subagent(
                                                SubagentKind::Temporary,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .text_size(px(11.5))
                                        .text_color(Theme::text_secondary())
                                        .child("+ Temporary"),
                                ),
                        )
                        .children(project.subagents.into_iter().map(|subagent| {
                            let is_selected =
                                active_subagent_id.as_deref() == Some(subagent.id.as_str());
                            let select_project_id = project.id.clone();
                            let select_sub_id = subagent.id.clone();
                            let delete_project_id = project.id.clone();
                            let delete_sub_id = subagent.id.clone();
                            let dot_color = match subagent.status {
                                SubagentStatus::Running => Theme::accent_caution(),
                                SubagentStatus::Completed => rgb(0x5fa876).into(),
                                SubagentStatus::Failed => rgb(0xd45b5b).into(),
                                SubagentStatus::Idle => Theme::text_subtle(),
                            };
                            div()
                                .id(SharedString::from(format!("inspector-sub-{}", subagent.id)))
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(7.0))
                                .when(is_selected, |row| row.bg(Theme::sidebar_item_active()))
                                .when(!is_selected, |row| {
                                    row.hover(|style| style.bg(Theme::sidebar_item_hover()))
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "inspector-sub-open-{}",
                                            subagent.id
                                        )))
                                        .flex_1()
                                        .min_w_0()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            app.select_subagent(
                                                &select_project_id,
                                                &select_sub_id,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .truncate()
                                                .text_size(px(12.5))
                                                .text_color(Theme::text_secondary())
                                                .child(subagent.name),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(Theme::text_subtle())
                                                .child(subagent.kind.label()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "inspector-sub-del-{}",
                                            subagent.id
                                        )))
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::composer_control_hover()))
                                        .on_click(cx.listener(move |app, _event, _window, cx| {
                                            app.delete_subagent(
                                                &delete_project_id,
                                                &delete_sub_id,
                                                cx,
                                            );
                                        }))
                                        .text_size(px(12.0))
                                        .text_color(Theme::text_muted())
                                        .child("×"),
                                )
                        })),
                )
        })
        .child(
            div()
                .pt(px(6.0))
                .border_t_1()
                .border_color(Theme::divider())
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Theme::text_primary())
                        .child("Remote Control (Tailscale)"),
                )
                .child(inspector_row("Status", remote_state))
                .child(inspector_row("Allowed Accounts", allowed_summary))
                .child(inspector_row("Listeners", bind_summary))
                .when_some(tailscale.dns_name.clone(), |section, dns_name| {
                    section.child(inspector_row("MagicDNS", dns_name))
                }),
        )
}

fn render_pipeline_gates_inspector(
    pipeline: buster::state::ProjectPipelineState,
) -> impl IntoElement {
    let gates: [(&str, bool); 6] = [
        ("Brain recalled", pipeline.brain_recalled),
        ("Repo rules loaded", pipeline.repo_rules_summary.is_some()),
        ("Dragonfly review passed", pipeline.review_passed),
        ("User review sign-off", pipeline.user_review_approved),
        ("PR stack verified", pipeline.stack_verified),
        (
            "Published to GitHub",
            !pipeline.published_pr_urls.is_empty(),
        ),
    ];
    div()
        .pt(px(8.0))
        .border_t_1()
        .border_color(Theme::divider())
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text_primary())
                .child("Pipeline Gates"),
        )
        .children(gates.into_iter().map(|(label, passed)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(div().size(px(6.0)).rounded_full().bg(if passed {
                    rgb(0x5fa876).into()
                } else {
                    Theme::text_disabled()
                }))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(if passed {
                            Theme::text_secondary()
                        } else {
                            Theme::text_subtle()
                        })
                        .child(label),
                )
        }))
        .when(!pipeline.published_pr_urls.is_empty(), |section| {
            section.child(inspector_row(
                "Published PRs",
                pipeline.published_pr_urls.join("\n"),
            ))
        })
}

fn render_spec_inspector(spec: ProjectSpec) -> impl IntoElement {
    let safeguards = spec.safeguards;
    div()
        .pt(px(8.0))
        .border_t_1()
        .border_color(Theme::divider())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text_primary())
                .child("Harness Policy"),
        )
        .child(inspector_row("Goal", spec.goal))
        .child(inspector_row(
            "Capabilities",
            format!(
                "Edits: {} · Shell: {}",
                if safeguards.allow_file_edits {
                    "on"
                } else {
                    "blocked"
                },
                if safeguards.allow_shell {
                    "on"
                } else {
                    "blocked"
                }
            ),
        ))
        .when(!safeguards.allowed_path_prefixes.is_empty(), |column| {
            column.child(inspector_row(
                "Allowed Paths",
                safeguards.allowed_path_prefixes.join(", "),
            ))
        })
        .when(!safeguards.blocked_path_patterns.is_empty(), |column| {
            column.child(inspector_row(
                "Blocked Paths",
                safeguards.blocked_path_patterns.join(", "),
            ))
        })
        .when(!safeguards.blocked_command_patterns.is_empty(), |column| {
            column.child(inspector_row(
                "Blocked Commands",
                safeguards.blocked_command_patterns.join(", "),
            ))
        })
        .when(!spec.verification_commands.is_empty(), |column| {
            column.child(inspector_row(
                "Verification Gate",
                spec.verification_commands
                    .into_iter()
                    .map(|item| format!("• {item}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ))
        })
}

fn inspector_row(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(Theme::text_muted())
                .child(label),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(Theme::text_secondary())
                .child(value),
        )
}
fn render_blocker_modal(
    project_id: String,
    blocker: ProjectBlocker,
    blocker_input: &Entity<TextInput>,
    question_inputs: &[Entity<TextInput>; 3],
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    let backdrop_dismiss_id = blocker.id.clone();
    let close_dismiss_id = blocker.id.clone();
    let clear_project_id = project_id;
    let ticket_badge = blocker.ticket_id.clone();
    let questions = blocker.questions.clone();
    let options = blocker.options.clone();
    let has_questions = !questions.is_empty();
    let question_snapshots: [String; 3] = [
        question_inputs[0].read(cx).text_snapshot(),
        question_inputs[1].read(cx).text_snapshot(),
        question_inputs[2].read(cx).text_snapshot(),
    ];
    let general_snapshot = blocker_input.read(cx).text_snapshot().trim().to_string();

    div()
        .id("blocker-modal-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.0))
        .py(px(28.0))
        .on_scroll(|_event, _window, cx| {
            cx.stop_propagation();
        })
        .on_click(cx.listener(move |app, _event, _window, cx| {
            app.dismiss_blocker_popup(&backdrop_dismiss_id, cx);
        }))
        .child(
            div()
                .id("blocker-modal-card")
                .w(px(680.0))
                .max_w_full()
                .max_h(px(410.0))
                .p(px(20.0))
                .rounded(px(14.0))
                .bg(Theme::composer_card_bg())
                .border_1()
                .border_color(Theme::composer_card_border())
                .flex()
                .flex_col()
                .gap(px(14.0))
                .overflow_hidden()
                .on_click(|_event, _window, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(8.0))
                                        .rounded_full()
                                        .bg(rgb(0xd45b5b)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .truncate()
                                        .text_size(px(14.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::text_primary())
                                        .child(blocker.title),
                                )
                                .when_some(ticket_badge, |row, ticket_id| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(11.5))
                                            .text_color(Theme::text_subtle())
                                            .child(ticket_id),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .id("blocker-modal-clear-btn")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(
                                            move |app, _event, _window, cx| {
                                                app.clear_project_blocker(&clear_project_id, cx);
                                            },
                                        ))
                                        .text_size(px(11.0))
                                        .text_color(Theme::text_subtle())
                                        .child("Clear"),
                                )
                                .child(
                                    div()
                                        .id("blocker-modal-close-btn")
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(
                                            move |app, _event, _window, cx| {
                                                app.dismiss_blocker_popup(&close_dismiss_id, cx);
                                            },
                                        ))
                                        .text_size(px(14.0))
                                        .text_color(Theme::text_muted())
                                        .child("×"),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("blocker-modal-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_row()
                        .gap(px(18.0))
                        .child(
                            div()
                                .when(has_questions, |col| col.w(px(225.0)).flex_none())
                                .when(!has_questions, |col| col.flex_1())
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .line_height(px(18.5))
                                        .text_color(Theme::text_primary())
                                        .child(blocker.action_required),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .line_height(px(17.0))
                                        .text_color(Theme::text_muted())
                                        .child(blocker.reason),
                                )
                                .when(has_questions && !options.is_empty(), |left_col| {
                                    left_col.child(
                                        div()
                                            .pt(px(6.0))
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(5.0))
                                            .children(options.iter().cloned().enumerate().map(
                                                |(index, option)| {
                                                    let is_picked = general_snapshot == option;
                                                    let chosen = option.clone();
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "blocker-shortcut-{index}"
                                                        )))
                                                        .px(px(9.0))
                                                        .py(px(4.0))
                                                        .rounded(px(999.0))
                                                        .bg(if is_picked {
                                                            Theme::send_button_bg()
                                                        } else {
                                                            Theme::sidebar_item_active()
                                                        })
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            if is_picked {
                                                                style
                                                            } else {
                                                                style.bg(
                                                                    Theme::composer_control_hover(),
                                                                )
                                                            }
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                app.select_blocker_option(
                                                                    &chosen,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(if is_picked {
                                                            Theme::send_button_icon()
                                                        } else {
                                                            Theme::text_secondary()
                                                        })
                                                        .child(option)
                                                },
                                            )),
                                    )
                                }),
                        )
                        .when(has_questions, |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(16.0))
                                    .border_l_1()
                                    .border_color(Theme::divider())
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .children(questions.into_iter().take(3).enumerate().map(
                                        |(index, question)| {
                                            let input_entity = question_inputs[index].clone();
                                            let current_value =
                                                question_snapshots[index].trim().to_string();
                                            let q_options = question.options;
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .line_height(px(16.5))
                                                        .text_color(Theme::text_primary())
                                                        .child(question.prompt),
                                                )
                                                .when(!q_options.is_empty(), |block| {
                                                    block.child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .flex_wrap()
                                                            .gap(px(5.0))
                                                            .children(
                                                                q_options
                                                                    .into_iter()
                                                                    .enumerate()
                                                                    .map(|(opt_idx, choice)| {
                                                                        let is_picked =
                                                                            current_value == choice;
                                                                        let pick_val =
                                                                            choice.clone();
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "blocker-q{index}-opt-{opt_idx}"
                                                                                ),
                                                                            ))
                                                                            .px(px(8.0))
                                                                            .py(px(3.0))
                                                                            .rounded(px(999.0))
                                                                            .bg(if is_picked {
                                                                                Theme::send_button_bg()
                                                                            } else {
                                                                                Theme::sidebar_item_active()
                                                                            })
                                                                            .cursor_pointer()
                                                                            .hover(|style| {
                                                                                if is_picked {
                                                                                    style
                                                                                } else {
                                                                                    style.bg(
                                                                                        Theme::composer_control_hover(),
                                                                                    )
                                                                                }
                                                                            })
                                                                            .on_click(cx.listener(
                                                                                move |app,
                                                                                      _event,
                                                                                      _window,
                                                                                      cx| {
                                                                                    app.select_blocker_question_option(
                                                                                        index,
                                                                                        &pick_val,
                                                                                        cx,
                                                                                    );
                                                                                },
                                                                            ))
                                                                            .text_size(px(11.0))
                                                                            .text_color(if is_picked {
                                                                                Theme::send_button_icon()
                                                                            } else {
                                                                                Theme::text_secondary()
                                                                            })
                                                                            .child(choice)
                                                                    }),
                                                            ),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .px(px(9.0))
                                                        .py(px(5.0))
                                                        .rounded(px(7.0))
                                                        .bg(Theme::workspace_bg())
                                                        .child(input_entity),
                                                )
                                        },
                                    )),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .pt(px(12.0))
                        .border_t_1()
                        .border_color(Theme::divider())
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .when(!has_questions && !options.is_empty(), |footer| {
                            footer.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .children(options.into_iter().enumerate().map(
                                        |(index, option)| {
                                            let is_picked = general_snapshot == option;
                                            let chosen = option.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "blocker-option-{index}"
                                                )))
                                                .px(px(10.0))
                                                .py(px(5.0))
                                                .rounded(px(999.0))
                                                .bg(if is_picked {
                                                    Theme::send_button_bg()
                                                } else {
                                                    Theme::sidebar_item_active()
                                                })
                                                .cursor_pointer()
                                                .hover(|style| {
                                                    if is_picked {
                                                        style
                                                    } else {
                                                        style.bg(Theme::composer_control_hover())
                                                    }
                                                })
                                                .on_click(cx.listener(
                                                    move |app, _event, _window, cx| {
                                                        app.select_blocker_option(&chosen, cx);
                                                    },
                                                ))
                                                .text_size(px(12.0))
                                                .text_color(if is_picked {
                                                    Theme::send_button_icon()
                                                } else {
                                                    Theme::text_primary()
                                                })
                                                .child(option)
                                        },
                                    )),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(Theme::workspace_bg())
                                        .child(blocker_input.clone()),
                                )
                                .child(
                                    div()
                                        .id("blocker-modal-submit-btn")
                                        .flex_none()
                                        .px(px(14.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(Theme::send_button_bg())
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::send_button_bg_hover()))
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            let _ = window;
                                            app.submit_blocker(None, None, cx);
                                        }))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::send_button_icon())
                                        .child("Submit"),
                                ),
                        ),
                ),
        )
}
