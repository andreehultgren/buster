use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px, rgb, rgba, svg};

use crate::components::{ActiveView, BusterApp};
use crate::theme::Theme;
use buster::state::{Project, SubagentStatus, TaskMode, WorkspaceState};

pub fn render_sidebar(
    state: &WorkspaceState,
    active_view: ActiveView,
    archived_open: bool,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    let can_go_back = state.can_go_back();
    let can_go_forward = state.can_go_forward();
    let repos = state.repos.clone();
    let active_repo_id = state.active_repo_id.clone();
    let active_project_id = state.active_project_id.clone();
    let active_subagent_id = state.active_subagent_id.clone();
    let recent_projects: Vec<(String, String)> = state
        .recent_projects()
        .into_iter()
        .map(|project| (project.id.clone(), project.name.clone()))
        .collect();
    let archived_projects: Vec<Project> = state.archived_projects().into_iter().cloned().collect();
    let blocked_project_count = state
        .projects
        .iter()
        .filter(|project| !project.archived && project.blocker.is_some())
        .count();

    div()
        .w(Theme::SIDEBAR_WIDTH)
        .flex_none()
        .h_full()
        .bg(Theme::sidebar_bg())
        .border_r_1()
        .border_color(Theme::divider())
        .flex()
        .flex_col()
        .child(
            div()
                .h(Theme::TITLEBAR_HEIGHT)
                .w_full()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pl(px(80.0))
                .pr(px(10.0))
                .child(sidebar_icon_button(
                    "sidebar-collapse-btn",
                    "icons/sidebar-left.svg",
                    px(15.0),
                    Theme::icon_default(),
                    cx.listener(|app, _event, _window, cx| {
                        app.toggle_sidebar(cx);
                    }),
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("history-back-btn")
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_go_back, |button| {
                                    button
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(|app, _event, _window, cx| {
                                            app.go_back(cx);
                                        }))
                                })
                                .child(svg().path("icons/chevron-left.svg").size(px(14.0)).text_color(
                                    if can_go_back {
                                        Theme::icon_default()
                                    } else {
                                        Theme::text_disabled()
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("history-forward-btn")
                                .size(px(24.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_go_forward, |button| {
                                    button
                                        .cursor_pointer()
                                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                        .on_click(cx.listener(|app, _event, _window, cx| {
                                            app.go_forward(cx);
                                        }))
                                })
                                .child(
                                    svg()
                                        .path("icons/chevron-right.svg")
                                        .size(px(14.0))
                                        .text_color(if can_go_forward {
                                            Theme::icon_default()
                                        } else {
                                            Theme::text_disabled()
                                        }),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(14.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id("brand-menu-btn")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                        .on_click(cx.listener(|app, _event, window, cx| {
                            app.open_command_palette(window, cx);
                        }))
                        .child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_primary())
                                .child("Buster"),
                        )
                        .child(
                            svg()
                                .path("icons/chevron-down.svg")
                                .size(px(12.0))
                                .text_color(Theme::text_muted()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .relative()
                                .child(sidebar_icon_button(
                                    "notifications-btn",
                                    "icons/bell.svg",
                                    px(15.0),
                                    if blocked_project_count > 0 {
                                        rgb(0xf48c8c).into()
                                    } else {
                                        Theme::icon_default()
                                    },
                                    cx.listener(|app, _event, window, cx| {
                                        app.jump_to_next_blocked_project(window, cx);
                                    }),
                                ))
                                .when(blocked_project_count > 0, |bell| {
                                    bell.child(
                                        div()
                                            .absolute()
                                            .top(px(3.0))
                                            .right(px(3.0))
                                            .size(px(6.0))
                                            .rounded_full()
                                            .bg(rgb(0xd45b5b)),
                                    )
                                }),
                        )
                        .child(sidebar_icon_button(
                            "search-btn",
                            "icons/search.svg",
                            px(15.0),
                            Theme::icon_default(),
                            cx.listener(|app, _event, window, cx| {
                                app.open_command_palette(window, cx);
                            }),
                        )),
                ),
        )
        .child(
            div()
                .id("sidebar-scroll-region")
                .flex_1()
                .w_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(primary_nav_row(
                            "nav-new-chat",
                            "icons/compose.svg",
                            "New task",
                            active_view == ActiveView::Chat && active_project_id.is_none(),
                            cx.listener(|app, _event, window, cx| {
                                app.start_new_project(window, cx);
                            }),
                        ))
                        .child(primary_nav_row(
                            "nav-github",
                            "icons/github.svg",
                            "Github",
                            active_view == ActiveView::Github,
                            cx.listener(|app, _event, _window, cx| {
                                app.open_view(ActiveView::Github, cx);
                            }),
                        ))
                        .child(primary_nav_row(
                            "nav-tickets",
                            "icons/tickets.svg",
                            "Tickets",
                            active_view == ActiveView::Tickets,
                            cx.listener(|app, _event, _window, cx| {
                                app.open_view(ActiveView::Tickets, cx);
                            }),
                        ))
                        .child(primary_nav_row(
                            "nav-brain",
                            "icons/brain.svg",
                            "Brain",
                            active_view == ActiveView::Brain,
                            cx.listener(|app, _event, _window, cx| {
                                app.open_view(ActiveView::Brain, cx);
                            }),
                        )),
                )
                .child(
                    div()
                        .mt(px(18.0))
                        .px(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(section_heading("Repos"))
                        .children(repos.into_iter().map(|repo| {
                            let repo_id = repo.id.clone();
                            let repo_name = repo.name.clone();
                            let is_repo_selected = active_view == ActiveView::Chat
                                && active_repo_id == repo_id
                                && active_project_id.is_none();
                            let select_repo_id = repo_id.clone();
                            let repo_projects: Vec<Project> = state
                                .projects_for_repo(&repo_id)
                                .into_iter()
                                .cloned()
                                .collect();
                            let ungrouped: Vec<Project> = repo_projects
                                .iter()
                                .filter(|project| project.group.is_none())
                                .cloned()
                                .collect();
                            let group_names = state.groups_for_repo(&repo_id);

                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .mb(px(6.0))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("repo-{repo_id}")))
                                        .h(px(32.0))
                                        .px(px(8.0))
                                        .rounded(px(8.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .cursor_pointer()
                                        .when(is_repo_selected, |row| {
                                            row.bg(Theme::sidebar_item_active())
                                        })
                                        .when(!is_repo_selected, |row| {
                                            row.hover(|style| {
                                                style.bg(Theme::sidebar_item_hover())
                                            })
                                        })
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            app.select_repo(&select_repo_id, window, cx);
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/folder.svg")
                                                .size(px(14.0))
                                                .flex_none()
                                                .text_color(if is_repo_selected {
                                                    Theme::text_primary()
                                                } else {
                                                    Theme::icon_default()
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .truncate()
                                                .text_size(px(13.5))
                                                .text_color(if is_repo_selected {
                                                    Theme::text_primary()
                                                } else {
                                                    Theme::text_secondary()
                                                })
                                                .child(repo_name),
                                        ),
                                )
                                .when(repo_projects.is_empty(), |column| {
                                    column.child(
                                        div()
                                            .pl(px(30.0))
                                            .py(px(4.0))
                                            .text_size(px(12.5))
                                            .text_color(Theme::text_subtle())
                                            .child("No chats"),
                                    )
                                })
                                .children(group_names.into_iter().map(|group_name| {
                                    let collapsed = state.is_group_collapsed(&repo_id, &group_name);
                                    let grouped_projects: Vec<Project> = repo_projects
                                        .iter()
                                        .filter(|project| {
                                            project.group.as_deref() == Some(group_name.as_str())
                                        })
                                        .cloned()
                                        .collect();
                                    let toggle_repo_id = repo_id.clone();
                                    let toggle_group_name = group_name.clone();
                                    let delete_group_repo_id = repo_id.clone();
                                    let delete_group_name = group_name.clone();
                                    let group_row_name = SharedString::from(format!(
                                        "repo-group-row-{repo_id}-{group_name}"
                                    ));
                                    let delete_group_btn_id = SharedString::from(format!(
                                        "delete-group-{repo_id}-{group_name}"
                                    ));
                                    let group_count = grouped_projects.len();
                                    let group_has_blocked = grouped_projects
                                        .iter()
                                        .any(|project| project.blocker.is_some());
                                    let group_has_working = !group_has_blocked
                                        && grouped_projects.iter().any(|project| {
                                            project
                                                .messages
                                                .last()
                                                .is_some_and(|message| message.streaming)
                                                || project
                                                    .subagents
                                                    .iter()
                                                    .any(|sub| sub.status == SubagentStatus::Running)
                                        });
                                    let active_proj_ref = active_project_id.clone();
                                    let active_sub_ref = active_subagent_id.clone();

                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "repo-group-{repo_id}-{group_name}"
                                                )))
                                                .group(group_row_name.clone())
                                                .h(px(26.0))
                                                .pl(px(20.0))
                                                .pr(px(8.0))
                                                .rounded(px(6.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .cursor_pointer()
                                                .hover(|style| {
                                                    style.bg(Theme::sidebar_item_hover())
                                                })
                                                .on_click(cx.listener(
                                                    move |app, _event, _window, cx| {
                                                        app.toggle_group_collapsed(
                                                            &toggle_repo_id,
                                                            &toggle_group_name,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(
                                                            svg()
                                                                .path(if collapsed {
                                                                    "icons/chevron-right.svg"
                                                                } else {
                                                                    "icons/chevron-down.svg"
                                                                })
                                                                .size(px(11.0))
                                                                .flex_none()
                                                                .text_color(Theme::text_muted()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .truncate()
                                                                .text_size(px(12.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(Theme::text_muted())
                                                                .child(group_name),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .when(collapsed && group_has_blocked, |row| {
                                                            row.child(
                                                                div()
                                                                    .size(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(rgb(0xd45b5b)),
                                                            )
                                                        })
                                                        .when(collapsed && group_has_working, |row| {
                                                            row.child(
                                                                div()
                                                                    .size(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(Theme::accent_caution()),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .text_size(px(11.0))
                                                                .text_color(Theme::text_subtle())
                                                                .child(group_count.to_string()),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(delete_group_btn_id)
                                                                .size(px(18.0))
                                                                .rounded(px(4.0))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .opacity(0.0)
                                                                .group_hover(
                                                                    group_row_name,
                                                                    |style| style.opacity(1.0),
                                                                )
                                                                .hover(|style| {
                                                                    style.bg(
                                                                        Theme::composer_control_hover(),
                                                                    )
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |app,
                                                                          _event,
                                                                          _window,
                                                                          cx| {
                                                                        cx.stop_propagation();
                                                                        app.delete_group(
                                                                            &delete_group_repo_id,
                                                                            &delete_group_name,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .text_size(px(11.5))
                                                                .text_color(Theme::text_muted())
                                                                .child("×"),
                                                        ),
                                                ),
                                        )
                                        .when(!collapsed, |column| {
                                            column.children(grouped_projects.into_iter().map(
                                                |project| {
                                                    render_project_item(
                                                        project,
                                                        px(34.0),
                                                        active_view,
                                                        active_proj_ref.as_deref(),
                                                        active_sub_ref.as_deref(),
                                                        cx,
                                                    )
                                                },
                                            ))
                                        })
                                }))
                                .children(ungrouped.into_iter().map(|project| {
                                    render_project_item(
                                        project,
                                        px(24.0),
                                        active_view,
                                        active_project_id.as_deref(),
                                        active_subagent_id.as_deref(),
                                        cx,
                                    )
                                }))
                        })),
                )
                .child(
                    div()
                        .mt(px(16.0))
                        .px(px(8.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(section_heading("Recents"))
                        .children(recent_projects.into_iter().map(|(project_id, name)| {
                            let is_selected = active_view == ActiveView::Chat
                                && active_project_id.as_deref() == Some(project_id.as_str())
                                && active_subagent_id.is_none();
                            let select_project_id = project_id.clone();
                            div()
                                .id(SharedString::from(format!("recent-project-{project_id}")))
                                .h(px(30.0))
                                .px(px(8.0))
                                .rounded(px(7.0))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .when(is_selected, |row| row.bg(Theme::sidebar_item_active()))
                                .when(!is_selected, |row| {
                                    row.hover(|style| style.bg(Theme::sidebar_item_hover()))
                                })
                                .on_click(cx.listener(move |app, _event, window, cx| {
                                    app.select_project(&select_project_id, window, cx);
                                }))
                                .child(
                                    div()
                                        .w_full()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .truncate()
                                        .text_size(px(13.0))
                                        .text_color(if is_selected {
                                            Theme::text_primary()
                                        } else {
                                            Theme::text_secondary()
                                        })
                                        .child(name),
                                )
                        })),
                )
                .when(!archived_projects.is_empty(), |scroll| {
                    let archived_count = archived_projects.len();
                    scroll.child(
                        div()
                            .px(px(8.0))
                            .pb(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("sidebar-archived-toggle")
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(Theme::sidebar_item_hover()))
                                    .on_click(cx.listener(|app, _event, _window, cx| {
                                        app.toggle_archived_section(cx);
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                svg()
                                                    .path(if archived_open {
                                                        "icons/chevron-down.svg"
                                                    } else {
                                                        "icons/chevron-right.svg"
                                                    })
                                                    .size(px(11.0))
                                                    .text_color(Theme::text_muted()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(Theme::text_muted())
                                                    .child("Archived"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(Theme::text_subtle())
                                            .child(archived_count.to_string()),
                                    ),
                            )
                            .when(archived_open, |column| {
                                column.children(archived_projects.into_iter().map(|project| {
                                    let select_id = project.id.clone();
                                    let restore_id = project.id.clone();
                                    let delete_id = project.id.clone();
                                    let is_selected = active_view == ActiveView::Chat
                                        && active_project_id.as_deref()
                                            == Some(project.id.as_str());
                                    div()
                                        .id(SharedString::from(format!(
                                            "archived-project-{}",
                                            project.id
                                        )))
                                        .h(px(28.0))
                                        .pl(px(18.0))
                                        .pr(px(6.0))
                                        .rounded(px(7.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(4.0))
                                        .cursor_pointer()
                                        .when(is_selected, |row| {
                                            row.bg(Theme::sidebar_item_active())
                                        })
                                        .when(!is_selected, |row| {
                                            row.hover(|style| {
                                                style.bg(Theme::sidebar_item_hover())
                                            })
                                        })
                                        .on_click(cx.listener(move |app, _event, window, cx| {
                                            app.select_project(&select_id, window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .truncate()
                                                .text_size(px(12.5))
                                                .text_color(Theme::text_muted())
                                                .child(project.name),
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
                                                        .id(SharedString::from(format!(
                                                            "restore-project-{}",
                                                            project.id
                                                        )))
                                                        .size(px(20.0))
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                cx.stop_propagation();
                                                                app.set_project_archived(
                                                                    &restore_id,
                                                                    false,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            svg()
                                                                .path("icons/archive.svg")
                                                                .size(px(12.0))
                                                                .text_color(Theme::text_secondary()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "delete-archived-project-{}",
                                                            project.id
                                                        )))
                                                        .size(px(20.0))
                                                        .rounded(px(4.0))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                cx.stop_propagation();
                                                                app.delete_project(&delete_id, cx);
                                                            },
                                                        ))
                                                        .child(
                                                            svg()
                                                                .path("icons/trash.svg")
                                                                .size(px(12.0))
                                                                .text_color(Theme::text_muted()),
                                                        ),
                                                ),
                                        )
                                }))
                            }),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(8.0))
                .py(px(10.0))
                .child(
                    div()
                        .id("sidebar-settings-btn")
                        .h(px(32.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .when(active_view == ActiveView::Settings, |row| {
                            row.bg(Theme::sidebar_item_active())
                        })
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .hover(|style| style.bg(Theme::sidebar_item_hover()))
                        .on_click(cx.listener(|app, _event, _window, cx| {
                            app.open_view(ActiveView::Settings, cx);
                        }))
                        .child(
                            svg()
                                .path("icons/settings.svg")
                                .size(px(15.0))
                                .flex_none()
                                .text_color(Theme::icon_default()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(if active_view == ActiveView::Settings {
                                    Theme::text_primary()
                                } else {
                                    Theme::text_muted()
                                })
                                .child("Settings"),
                        ),
                ),
        )
}

fn render_project_item(
    project: Project,
    indent: gpui::Pixels,
    active_view: ActiveView,
    active_project_id: Option<&str>,
    active_subagent_id: Option<&str>,
    cx: &mut Context<BusterApp>,
) -> AnyElement {
    let project_id = project.id.clone();
    let select_project_id = project.id.clone();
    let archive_project_id = project.id.clone();
    let delete_project_id = project.id.clone();
    let is_project_selected = active_view == ActiveView::Chat
        && active_project_id == Some(project_id.as_str())
        && active_subagent_id.is_none();
    let is_blocked = project.blocker.is_some();
    let running_subagent_count = project
        .subagents
        .iter()
        .filter(|sub| sub.status == SubagentStatus::Running)
        .count();
    let is_orchestrator_working = project
        .messages
        .last()
        .is_some_and(|message| message.streaming);
    let is_working = !is_blocked && (running_subagent_count > 0 || is_orchestrator_working);
    let sub_indent = indent + px(12.0);

    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .child(
            div()
                .id(SharedString::from(format!("project-{project_id}")))
                .group(SharedString::from(format!("project-row-{project_id}")))
                .h(px(29.0))
                .pl(indent)
                .pr(px(6.0))
                .rounded(px(7.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .cursor_pointer()
                .when(is_project_selected, |row| {
                    row.bg(Theme::sidebar_item_active())
                })
                .when(!is_project_selected, |row| {
                    row.hover(|style| style.bg(Theme::sidebar_item_hover()))
                })
                .on_click(cx.listener(move |app, _event, window, cx| {
                    app.select_project(&select_project_id, window, cx);
                }))
                .when(is_blocked, |row| {
                    row.child(
                        div()
                            .size(px(7.0))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(0xd45b5b)),
                    )
                })
                .when(is_working, |row| {
                    row.child(
                        div()
                            .size(px(7.0))
                            .flex_none()
                            .rounded_full()
                            .bg(Theme::accent_caution()),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .truncate()
                        .text_size(px(13.0))
                        .text_color(if is_project_selected {
                            Theme::text_primary()
                        } else {
                            Theme::text_secondary()
                        })
                        .child(project.name),
                )
                .when(project.task_mode != TaskMode::Coding, |row| {
                    let (badge_bg, badge_color) = match project.task_mode {
                        TaskMode::FastAnswer => (rgba(0x5fa87622), rgb(0x7cc892)),
                        TaskMode::Analysis => (rgba(0x88c0d022), rgb(0x88c0d0)),
                        TaskMode::Coding => (rgba(0xffffff10), rgb(0x9a9a9a)),
                    };
                    row.child(
                        div()
                            .flex_none()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(badge_bg)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(badge_color)
                            .child(project.task_mode.short_label()),
                    )
                })
                .when(is_blocked, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(rgba(0xd45b5b2a))
                            .border_1()
                            .border_color(rgba(0xd45b5b88))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xf48c8c))
                            .child("Blocked"),
                    )
                })
                .when(is_working, |row| {
                    let working_label = if running_subagent_count > 0 {
                        format!("{running_subagent_count} working")
                    } else {
                        "Working".to_string()
                    };
                    row.child(
                        div()
                            .flex_none()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(rgba(0xe0a45824))
                            .border_1()
                            .border_color(rgba(0xe0a45866))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Theme::accent_caution())
                            .child(working_label),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .opacity(if is_project_selected { 1.0 } else { 0.0 })
                        .group_hover(
                            SharedString::from(format!("project-row-{project_id}")),
                            |style| style.opacity(1.0),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("archive-project-{project_id}")))
                                .size(px(20.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::composer_control_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    cx.stop_propagation();
                                    app.set_project_archived(&archive_project_id, true, cx);
                                }))
                                .child(
                                    svg()
                                        .path("icons/archive.svg")
                                        .size(px(12.0))
                                        .text_color(Theme::text_muted()),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("delete-project-{project_id}")))
                                .size(px(20.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::composer_control_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    cx.stop_propagation();
                                    app.delete_project(&delete_project_id, cx);
                                }))
                                .child(
                                    svg()
                                        .path("icons/trash.svg")
                                        .size(px(12.0))
                                        .text_color(Theme::text_muted()),
                                ),
                        ),
                ),
        )
        .children(project.subagents.into_iter().map(|subagent| {
            let is_sub_selected = active_view == ActiveView::Chat
                && active_project_id == Some(project_id.as_str())
                && active_subagent_id == Some(subagent.id.as_str());
            let click_project_id = project_id.clone();
            let click_sub_id = subagent.id.clone();
            let delete_sub_project_id = project_id.clone();
            let delete_sub_id = subagent.id.clone();
            let sub_row_group =
                SharedString::from(format!("sub-row-{}-{}", project_id, subagent.id));
            let dot_color = match subagent.status {
                SubagentStatus::Running => Theme::accent_caution(),
                SubagentStatus::Completed => rgb(0x5fa876).into(),
                SubagentStatus::Failed => rgb(0xd45b5b).into(),
                SubagentStatus::Idle => Theme::text_subtle(),
            };
            div()
                .id(SharedString::from(format!(
                    "project-sub-{}-{}",
                    project_id, subagent.id
                )))
                .group(sub_row_group.clone())
                .h(px(26.0))
                .pl(sub_indent)
                .pr(px(8.0))
                .rounded(px(6.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .cursor_pointer()
                .when(is_sub_selected, |row| row.bg(Theme::sidebar_item_active()))
                .when(!is_sub_selected, |row| {
                    row.hover(|style| style.bg(Theme::sidebar_item_hover()))
                })
                .on_click(cx.listener(move |app, _event, window, cx| {
                    app.select_subagent(&click_project_id, &click_sub_id, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().size(px(6.0)).flex_none().rounded_full().bg(dot_color))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(if is_sub_selected {
                                    Theme::text_primary()
                                } else {
                                    Theme::text_muted()
                                })
                                .child(subagent.name),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if subagent.status == SubagentStatus::Running {
                                    Theme::accent_caution()
                                } else {
                                    Theme::text_subtle()
                                })
                                .child(if subagent.status == SubagentStatus::Running {
                                    "Working"
                                } else {
                                    subagent.kind.label()
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "sidebar-delete-sub-{}-{}",
                                    project_id, subagent.id
                                )))
                                .size(px(18.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(if is_sub_selected { 0.8 } else { 0.0 })
                                .group_hover(sub_row_group, |style| style.opacity(1.0))
                                .hover(|style| style.bg(Theme::composer_control_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    cx.stop_propagation();
                                    app.delete_subagent(&delete_sub_project_id, &delete_sub_id, cx);
                                }))
                                .child(
                                    svg()
                                        .path("icons/trash.svg")
                                        .size(px(11.0))
                                        .text_color(Theme::text_muted()),
                                ),
                        ),
                )
        }))
        .into_any_element()
}

fn section_heading(label: &'static str) -> impl IntoElement {
    div()
        .px(px(8.0))
        .pb(px(4.0))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(Theme::text_muted())
        .child(label)
}

fn primary_nav_row(
    id: &'static str,
    icon_path: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer()
        .when(active, |row| row.bg(Theme::sidebar_item_active()))
        .when(!active, |row| {
            row.hover(|style| style.bg(Theme::sidebar_item_hover()))
        })
        .on_click(on_click)
        .child(
            svg()
                .path(icon_path)
                .size(px(14.5))
                .flex_none()
                .text_color(if active {
                    Theme::text_primary()
                } else {
                    Theme::icon_default()
                }),
        )
        .child(
            div()
                .text_size(px(13.5))
                .text_color(if active {
                    Theme::text_primary()
                } else {
                    Theme::text_secondary()
                })
                .child(label),
        )
}

fn sidebar_icon_button(
    id: &'static str,
    icon_path: &'static str,
    icon_size: gpui::Pixels,
    icon_color: gpui::Hsla,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(Theme::sidebar_item_hover()))
        .on_click(on_click)
        .child(svg().path(icon_path).size(icon_size).text_color(icon_color))
}
