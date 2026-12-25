use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px, rgb, rgba};

use crate::components::markdown::render_markdown;
use crate::components::{ActiveView, BrainTab, BusterApp, GithubTab, TicketFilter};
use crate::theme::Theme;
use buster::protocol::{
    BrainEntry, BrainNoteResponse, BrainPriority, GithubPr, TicketItem, TicketStatus,
};

pub fn render_active_section(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    match app.active_view {
        ActiveView::Github => render_github_view(app, cx).into_any_element(),
        ActiveView::Tickets => render_tickets_view(app, cx).into_any_element(),
        ActiveView::Brain => render_brain_view(app, cx).into_any_element(),
        ActiveView::Settings => render_settings_view(app, cx).into_any_element(),
        ActiveView::Chat => div().into_any_element(),
    }
}

fn render_github_view(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let active_tab = app.github_tab;
    let loading = app.github_loading;
    let authored_count = app.github_data.authored_prs.len();
    let review_count = app.github_data.review_requested_prs.len();
    let error = app.github_data.error.clone();
    let prs: Vec<GithubPr> = match active_tab {
        GithubTab::Authored => app.github_data.authored_prs.clone(),
        GithubTab::ReviewRequested => app.github_data.review_requested_prs.clone(),
    };

    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(28.0))
                .pt(px(8.0))
                .pb(px(14.0))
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
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_primary())
                                .child("Github"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(filter_pill(
                                    "gh-tab-authored",
                                    format!("My PRs ({authored_count})"),
                                    active_tab == GithubTab::Authored,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_github_tab(GithubTab::Authored, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "gh-tab-review",
                                    format!("Review Requested ({review_count})"),
                                    active_tab == GithubTab::ReviewRequested,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_github_tab(GithubTab::ReviewRequested, cx);
                                    }),
                                )),
                        ),
                )
                .child(action_button(
                    "gh-refresh-btn",
                    if loading { "Refreshing..." } else { "Refresh" },
                    cx.listener(|app, _event, _window, cx| {
                        app.refresh_github(cx);
                    }),
                )),
        )
        .child(
            div()
                .id("github-scroll")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .px(px(28.0))
                .py(px(18.0))
                .child(
                    div()
                        .w_full()
                        .max_w(px(860.0))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .when_some(error, |column, message| column.child(error_banner(message)))
                        .when(loading && prs.is_empty(), |column| {
                            column.child(empty_hint("Loading pull requests from gh..."))
                        })
                        .when(!loading && prs.is_empty(), |column| {
                            column.child(empty_hint("No open pull requests in this view."))
                        })
                        .children(prs.into_iter().map(|pr| render_pr_card(pr, cx))),
                ),
        )
}

fn render_pr_card(pr: GithubPr, cx: &mut Context<BusterApp>) -> AnyElement {
    let open_url = pr.url.clone();
    let ask_prompt = format!(
        "Inspect GitHub PR {}#{} ({}): {}",
        pr.repository, pr.number, pr.title, pr.url
    );
    let card_id = SharedString::from(format!("gh-pr-{}-{}", pr.repository, pr.number));
    let open_id = SharedString::from(format!("gh-open-{}-{}", pr.repository, pr.number));
    let ask_id = SharedString::from(format!("gh-ask-{}-{}", pr.repository, pr.number));
    let status_label = if pr.is_draft { "Draft" } else { "Open" };
    let status_color = if pr.is_draft {
        Theme::text_muted()
    } else {
        rgb(0x5fa876).into()
    };

    div()
        .id(card_id)
        .w_full()
        .min_w_0()
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(rgb(0x1b1b1b))
        .border_1()
        .border_color(Theme::composer_tray_border())
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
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
                                .text_color(Theme::text_muted())
                                .child(format!("{} #{}", pr.repository, pr.number)),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(5.0))
                                .bg(Theme::sidebar_item_active())
                                .text_size(px(11.0))
                                .text_color(Theme::text_secondary())
                                .child(status_label),
                        )
                        .when_some(pr.author, |row, author| {
                            row.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(Theme::text_subtle())
                                    .child(format!("@{author}")),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(Theme::text_subtle())
                                .child(pr.updated_at),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_primary())
                        .child(pr.title),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(action_button_owned(
                    open_id,
                    "Open",
                    cx.listener(move |_app, _event, _window, cx| {
                        cx.open_url(&open_url);
                    }),
                ))
                .child(action_button_owned(
                    ask_id,
                    "Ask Buster",
                    cx.listener(move |app, _event, window, cx| {
                        app.ask_buster_about(&ask_prompt, window, cx);
                    }),
                )),
        )
        .into_any_element()
}

fn render_tickets_view(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let loading = app.tickets_loading;
    let active_filter = app.ticket_filter;
    let error = app.tickets_data.error.clone();
    let total_count = app.tickets_data.tickets.len();
    let tickets: Vec<TicketItem> = app
        .tickets_data
        .tickets
        .iter()
        .filter(|ticket| match active_filter {
            TicketFilter::All => true,
            TicketFilter::Todo => ticket.status == TicketStatus::Todo,
            TicketFilter::InProgress => ticket.status == TicketStatus::InProgress,
            TicketFilter::Done => ticket.status == TicketStatus::Done,
        })
        .cloned()
        .collect();

    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(28.0))
                .pt(px(8.0))
                .pb(px(14.0))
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
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_primary())
                                .child(format!("Tickets ({total_count})")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(filter_pill(
                                    "ticket-filter-all",
                                    "All".to_string(),
                                    active_filter == TicketFilter::All,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_ticket_filter(TicketFilter::All, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "ticket-filter-todo",
                                    "Todo".to_string(),
                                    active_filter == TicketFilter::Todo,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_ticket_filter(TicketFilter::Todo, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "ticket-filter-in-progress",
                                    "In Progress".to_string(),
                                    active_filter == TicketFilter::InProgress,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_ticket_filter(TicketFilter::InProgress, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "ticket-filter-done",
                                    "Done".to_string(),
                                    active_filter == TicketFilter::Done,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_ticket_filter(TicketFilter::Done, cx);
                                    }),
                                )),
                        ),
                )
                .child(action_button(
                    "tickets-refresh-btn",
                    if loading { "Refreshing..." } else { "Refresh" },
                    cx.listener(|app, _event, _window, cx| {
                        app.refresh_tickets(cx);
                    }),
                )),
        )
        .child(
            div()
                .id("tickets-scroll")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .px(px(28.0))
                .py(px(18.0))
                .child(
                    div()
                        .w_full()
                        .max_w(px(860.0))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px(px(12.0))
                                .py(px(10.0))
                                .rounded(px(12.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::composer_card_border())
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(div().flex_1().min_w_0().child(app.ticket_input.clone()))
                                .child(action_button(
                                    "ticket-add-btn",
                                    "Add ticket",
                                    cx.listener(|app, _event, window, cx| {
                                        app.trigger_create_ticket(window, cx);
                                    }),
                                )),
                        )
                        .when_some(error, |column, message| column.child(error_banner(message)))
                        .when(loading && tickets.is_empty(), |column| {
                            column.child(empty_hint("Loading local tickets..."))
                        })
                        .when(!loading && tickets.is_empty(), |column| {
                            column.child(empty_hint(
                                "No local tickets yet. Add one above to store it in ~/.buster/tickets.json.",
                            ))
                        })
                        .children(tickets.into_iter().map(|ticket| render_ticket_card(ticket, cx))),
                ),
        )
}

fn render_ticket_card(ticket: TicketItem, cx: &mut Context<BusterApp>) -> AnyElement {
    let ticket_id = ticket.id.clone();
    let delete_id = ticket.id.clone();
    let status = ticket.status;
    let ask_prompt = format!("Work on local ticket {}: {}", ticket.identifier, ticket.title);
    let card_id = SharedString::from(format!("ticket-card-{}", ticket.id));
    let status_id = SharedString::from(format!("ticket-status-{}", ticket.id));
    let ask_id = SharedString::from(format!("ticket-ask-{}", ticket.id));
    let del_btn_id = SharedString::from(format!("ticket-del-{}", ticket.id));
    let status_color = match status {
        TicketStatus::Todo => Theme::text_muted(),
        TicketStatus::InProgress => Theme::accent_caution(),
        TicketStatus::Done => rgb(0x5fa876).into(),
    };

    div()
        .id(card_id)
        .w_full()
        .min_w_0()
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(rgb(0x1b1b1b))
        .border_1()
        .border_color(Theme::composer_tray_border())
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_secondary())
                                .child(ticket.identifier),
                        )
                        .child(
                            div()
                                .id(status_id)
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(5.0))
                                .bg(Theme::sidebar_item_active())
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::composer_control_hover()))
                                .on_click(cx.listener(move |app, _event, _window, cx| {
                                    app.cycle_ticket_status(&ticket_id, status, cx);
                                }))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(div().size(px(6.0)).rounded_full().bg(status_color))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(Theme::text_secondary())
                                        .child(status.label()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(Theme::text_subtle())
                                .child(ticket.updated_at),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Theme::text_primary())
                        .child(ticket.title),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(action_button_owned(
                    ask_id,
                    "Ask Buster",
                    cx.listener(move |app, _event, window, cx| {
                        app.ask_buster_about(&ask_prompt, window, cx);
                    }),
                ))
                .child(action_button_owned(
                    del_btn_id,
                    "Delete",
                    cx.listener(move |app, _event, _window, cx| {
                        app.delete_ticket(&delete_id, cx);
                    }),
                )),
        )
        .into_any_element()
}

fn render_brain_view(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let loading = app.brain_loading;
    let active_tab = app.brain_tab;
    let total_count = app.brain_data.total_count;
    let priority_count = app.brain_data.priorities.len();
    let error = app.brain_data.error.clone();
    let selected_id = app.selected_brain_id.clone();
    let selected_note = app.selected_brain_note.clone();
    let priorities = app.brain_data.priorities.clone();
    let entries = app.brain_data.entries.clone();

    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(28.0))
                .pt(px(8.0))
                .pb(px(14.0))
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
                        .gap(px(14.0))
                        .child(
                            div()
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_primary())
                                .child("Brain"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(filter_pill(
                                    "brain-tab-priorities",
                                    format!("Priorities ({priority_count})"),
                                    active_tab == BrainTab::Priorities,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_brain_tab(BrainTab::Priorities, cx);
                                    }),
                                ))
                                .child(filter_pill(
                                    "brain-tab-memories",
                                    format!("Memories ({total_count})"),
                                    active_tab == BrainTab::Memories,
                                    cx.listener(|app, _event, _window, cx| {
                                        app.set_brain_tab(BrainTab::Memories, cx);
                                    }),
                                )),
                        ),
                )
                .child(action_button(
                    "brain-refresh-btn",
                    if loading { "Refreshing..." } else { "Refresh" },
                    cx.listener(|app, _event, _window, cx| {
                        app.refresh_brain(cx);
                    }),
                )),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(match active_tab {
                    BrainTab::Priorities => {
                        render_brain_priorities(priorities, loading, error, cx).into_any_element()
                    }
                    BrainTab::Memories => render_brain_memories(
                        entries,
                        selected_id,
                        selected_note,
                        loading,
                        error,
                        cx,
                    )
                    .into_any_element(),
                }),
        )
}

fn render_brain_priorities(
    priorities: Vec<BrainPriority>,
    loading: bool,
    error: Option<String>,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    div()
        .id("brain-priorities-scroll")
        .size_full()
        .min_w_0()
        .overflow_y_scroll()
        .px(px(28.0))
        .py(px(18.0))
        .child(
            div()
                .w_full()
                .max_w(px(860.0))
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .when_some(error, |column, message| column.child(error_banner(message)))
                .when(loading && priorities.is_empty(), |column| {
                    column.child(empty_hint("Loading priorities from Brain MCP..."))
                })
                .when(!loading && priorities.is_empty(), |column| {
                    column.child(empty_hint("No active priorities found."))
                })
                .children(priorities.into_iter().map(|priority| {
                    let ask_prompt = format!(
                        "Help me advance Brain priority #{} ({}):\n{}",
                        priority.rank, priority.title, priority.details
                    );
                    let card_id = SharedString::from(format!("brain-priority-{}", priority.id));
                    let ask_id = SharedString::from(format!("brain-priority-ask-{}", priority.id));
                    div()
                        .id(card_id)
                        .w_full()
                        .min_w_0()
                        .p(px(14.0))
                        .rounded(px(10.0))
                        .bg(rgb(0x1b1b1b))
                        .border_1()
                        .border_color(Theme::composer_tray_border())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .w_full()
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
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(6.0))
                                                .bg(Theme::sidebar_item_active())
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(Theme::text_primary())
                                                .child(format!("#{}", priority.rank)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(14.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(Theme::text_primary())
                                                .child(priority.title),
                                        ),
                                )
                                .child(action_button_owned(
                                    ask_id,
                                    "Ask Buster",
                                    cx.listener(move |app, _event, window, cx| {
                                        app.ask_buster_about(&ask_prompt, window, cx);
                                    }),
                                )),
                        )
                        .when(!priority.details.is_empty(), |card| {
                            card.child(render_markdown(&priority.details))
                        })
                })),
        )
}

fn render_brain_memories(
    entries: Vec<BrainEntry>,
    selected_id: Option<String>,
    selected_note: Option<BrainNoteResponse>,
    loading: bool,
    error: Option<String>,
    cx: &mut Context<BusterApp>,
) -> impl IntoElement {
    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_row()
        .child(
            div()
                .id("brain-list-scroll")
                .w(px(300.0))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(Theme::divider())
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .when_some(error, |column, message| column.child(error_banner(message)))
                .when(loading && entries.is_empty(), |column| {
                    column.child(empty_hint("Loading memories from Brain MCP..."))
                })
                .when(!loading && entries.is_empty(), |column| {
                    column.child(empty_hint("No memories returned."))
                })
                .children(entries.into_iter().map(|entry| {
                    let is_selected = selected_id.as_deref() == Some(entry.id.as_str());
                    let id_for_click = entry.id.clone();
                    let row_id = SharedString::from(format!("brain-row-{}", entry.id));
                    let meta = if entry.tags.is_empty() {
                        format!("{} · {}", entry.source, entry.updated_at)
                    } else {
                        format!(
                            "{} · {} · {}",
                            entry.source,
                            entry.tags.join(", "),
                            entry.updated_at
                        )
                    };
                    div()
                        .id(row_id)
                        .w_full()
                        .min_w_0()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(is_selected, |row| row.bg(Theme::sidebar_item_active()))
                        .when(!is_selected, |row| {
                            row.hover(|style| style.bg(Theme::sidebar_item_hover()))
                        })
                        .on_click(cx.listener(move |app, _event, _window, cx| {
                            app.select_brain_memory(&id_for_click, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if is_selected {
                                    Theme::text_primary()
                                } else {
                                    Theme::text_secondary()
                                })
                                .child(entry.title),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(Theme::text_subtle())
                                .child(meta),
                        )
                })),
        )
        .child(
            div()
                .id("brain-reader-scroll")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .px(px(28.0))
                .py(px(20.0))
                .child(match selected_note {
                    Some(note) => {
                        let open_url = note.url.clone();
                        let ask_prompt = format!(
                            "Review this Brain memory ({}) and help me act on it:\n\n{}",
                            note.title, note.content
                        );
                        let subtitle = if note.tags.is_empty() {
                            format!("{} · {}", note.source, note.updated_at)
                        } else {
                            format!(
                                "{} · {} · {}",
                                note.source,
                                note.tags.join(", "),
                                note.updated_at
                            )
                        };
                        div()
                            .w_full()
                            .max_w(px(740.0))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .pb(px(12.0))
                                    .border_b_1()
                                    .border_color(Theme::divider())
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
                                            .flex_col()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(17.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(Theme::text_primary())
                                                    .child(note.title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(Theme::text_muted())
                                                    .child(subtitle),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when(!open_url.is_empty(), |row| {
                                                row.child(action_button(
                                                    "brain-open-url-btn",
                                                    "Open",
                                                    cx.listener(move |_app, _event, _window, cx| {
                                                        cx.open_url(&open_url);
                                                    }),
                                                ))
                                            })
                                            .child(action_button(
                                                "brain-ask-btn",
                                                "Ask Buster",
                                                cx.listener(move |app, _event, window, cx| {
                                                    app.ask_buster_about(&ask_prompt, window, cx);
                                                }),
                                            )),
                                    ),
                            )
                            .when_some(note.error, |column, message| {
                                column.child(error_banner(message))
                            })
                            .child(render_markdown(&note.content))
                            .into_any_element()
                    }
                    None => empty_hint("Select a memory from Brain to read.")
                        .into_any_element(),
                }),
        )
}

fn filter_pill(
    id: &'static str,
    label: String,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .when(active, |pill| pill.bg(Theme::sidebar_item_active()))
        .when(!active, |pill| {
            pill.hover(|style| style.bg(Theme::sidebar_item_hover()))
        })
        .on_click(on_click)
        .text_size(px(12.5))
        .text_color(if active {
            Theme::text_primary()
        } else {
            Theme::text_muted()
        })
        .child(label)
}

fn action_button(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    action_button_owned(SharedString::from(id), label, on_click)
}

fn action_button_owned(
    id: SharedString,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(Theme::composer_card_bg())
        .border_1()
        .border_color(Theme::composer_card_border())
        .cursor_pointer()
        .hover(|style| style.bg(Theme::composer_control_hover()))
        .on_click(on_click)
        .text_size(px(12.0))
        .text_color(Theme::text_secondary())
        .child(label)
}

fn error_banner(message: String) -> impl IntoElement {
    div()
        .w_full()
        .min_w_0()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .bg(rgb(0x2b1b1b))
        .border_1()
        .border_color(rgb(0x5a2d2d))
        .text_size(px(12.5))
        .text_color(rgb(0xe8a0a0))
        .child(message)
}

fn empty_hint(message: &'static str) -> impl IntoElement {
    div()
        .py(px(24.0))
        .text_size(px(13.0))
        .text_color(Theme::text_muted())
        .child(message)
}
fn render_settings_view(app: &BusterApp, cx: &mut Context<BusterApp>) -> impl IntoElement {
    let templates = app.state.subagent_templates.clone();
    let editing_id = app.template_editing_id.clone();
    let kind_label = app.template_kind.label();
    let review_loading = app.subagent_review_loading;
    let review_data = app.subagent_review.clone();
    let model_label = app
        .template_model_id
        .as_deref()
        .and_then(|id| app.models.iter().find(|model| model.id == id))
        .map(|model| model.name.clone())
        .unwrap_or_else(|| "Active model".to_string());
    let allowed_logins = if app.tailscale.allowed_logins.is_empty() {
        "Local token only".to_string()
    } else {
        app.tailscale.allowed_logins.join(", ")
    };

    div()
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .flex_none()
                .px(px(28.0))
                .pt(px(8.0))
                .pb(px(14.0))
                .border_b_1()
                .border_color(Theme::divider())
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Theme::text_primary())
                        .child("Settings"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(Theme::text_muted())
                                .child(format!("{} subagents", templates.len())),
                        )
                        .child(
                            div()
                                .id("settings-review-roster-btn")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(Theme::send_button_bg())
                                .cursor_pointer()
                                .hover(|style| style.bg(Theme::send_button_bg_hover()))
                                .on_click(cx.listener(|app, _event, _window, cx| {
                                    app.run_subagent_review(cx);
                                }))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::send_button_icon())
                                .child(if review_loading {
                                    "Reviewing..."
                                } else {
                                    "Review Roster"
                                }),
                        ),
                ),
        )
        .child(
            div()
                .id("settings-view-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(28.0))
                .py(px(18.0))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .when_some(review_data, |scroll, review| {
                    let has_suggestions = !review.suggestions.is_empty();
                    scroll.child(
                        div()
                            .max_w(px(760.0))
                            .w_full()
                            .p(px(14.0))
                            .rounded(px(10.0))
                            .bg(Theme::composer_card_bg())
                            .border_1()
                            .border_color(Theme::composer_card_border())
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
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
                                                    .text_size(px(13.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(Theme::text_primary())
                                                    .child("Roster Review"),
                                            )
                                            .when(!review.reviewed_at.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(Theme::text_subtle())
                                                        .child(review.reviewed_at),
                                                )
                                            }),
                                    )
                                    .when(has_suggestions, |row| {
                                        row.child(
                                            div()
                                                .id("settings-apply-all-suggestions-btn")
                                                .px(px(10.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .bg(Theme::sidebar_item_active())
                                                .cursor_pointer()
                                                .hover(|style| {
                                                    style.bg(Theme::composer_control_hover())
                                                })
                                                .on_click(cx.listener(|app, _event, _window, cx| {
                                                    app.apply_all_subagent_suggestions(cx);
                                                }))
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(Theme::text_primary())
                                                .child("Apply all"),
                                        )
                                    }),
                            )
                            .when(!review.summary.is_empty(), |card| {
                                card.child(
                                    div()
                                        .text_size(px(12.5))
                                        .line_height(px(18.0))
                                        .text_color(Theme::text_secondary())
                                        .child(review.summary),
                                )
                            })
                            .when_some(review.error, |card, error| {
                                card.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(0xd45b5b))
                                        .child(error),
                                )
                            })
                            .when(!review.stats.is_empty(), |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .children(review.stats.into_iter().map(|stat| {
                                            let metric = if stat.total_runs == 0 {
                                                "0 runs".to_string()
                                            } else {
                                                let latency = stat
                                                    .avg_duration_ms
                                                    .map(|ms| format!(" · {:.1}s", ms as f64 / 1000.0))
                                                    .unwrap_or_default();
                                                format!(
                                                    "{}/{} ok · {} err{latency}",
                                                    stat.completed_runs,
                                                    stat.total_runs,
                                                    stat.failed_tool_calls
                                                )
                                            };
                                            div()
                                                .px(px(8.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .bg(Theme::workspace_bg())
                                                .border_1()
                                                .border_color(Theme::divider())
                                                .text_size(px(11.0))
                                                .text_color(Theme::text_secondary())
                                                .child(format!(
                                                    "{} ({}) · {metric}",
                                                    stat.template_name, stat.configured_model
                                                ))
                                        })),
                                )
                            })
                            .when(has_suggestions, |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .children(review.suggestions.into_iter().enumerate().map(
                                            |(index, suggestion)| {
                                                let model_badge = suggestion
                                                    .suggested_model_id
                                                    .as_deref()
                                                    .and_then(|id| {
                                                        app.models
                                                            .iter()
                                                            .find(|model| model.id == id)
                                                    })
                                                    .map(|model| model.name.clone())
                                                    .unwrap_or_else(|| "Active model".to_string());
                                                let action_label = match suggestion
                                                    .action
                                                    .to_lowercase()
                                                    .as_str()
                                                {
                                                    "add" => "Add",
                                                    "remove" => "Remove",
                                                    _ => "Update",
                                                };
                                                let badge_bg = match action_label {
                                                    "Remove" => rgba(0xd45b5b2a),
                                                    "Add" => rgba(0x5fa8762a),
                                                    _ => rgba(0x6fa8dc2a),
                                                };
                                                let badge_fg = match action_label {
                                                    "Remove" => rgb(0xf48c8c),
                                                    "Add" => rgb(0x7fd49a),
                                                    _ => rgb(0x8bc2f5),
                                                };
                                                div()
                                                    .px(px(10.0))
                                                    .py(px(8.0))
                                                    .rounded(px(8.0))
                                                    .bg(Theme::workspace_bg())
                                                    .border_1()
                                                    .border_color(Theme::divider())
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
                                                            .flex_col()
                                                            .gap(px(3.0))
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_row()
                                                                    .items_center()
                                                                    .gap(px(6.0))
                                                                    .child(
                                                                        div()
                                                                            .px(px(6.0))
                                                                            .py(px(1.0))
                                                                            .rounded(px(4.0))
                                                                            .bg(badge_bg)
                                                                            .text_size(px(10.0))
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(badge_fg)
                                                                            .child(action_label),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .text_size(px(12.5))
                                                                            .font_weight(
                                                                                FontWeight::SEMIBOLD,
                                                                            )
                                                                            .text_color(
                                                                                Theme::text_primary(),
                                                                            )
                                                                            .child(suggestion.name),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .px(px(6.0))
                                                                            .py(px(1.0))
                                                                            .rounded(px(4.0))
                                                                            .bg(
                                                                                Theme::sidebar_item_active(),
                                                                            )
                                                                            .text_size(px(10.5))
                                                                            .text_color(
                                                                                Theme::text_secondary(),
                                                                            )
                                                                            .child(model_badge),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(11.5))
                                                                    .text_color(
                                                                        Theme::text_secondary(),
                                                                    )
                                                                    .child(suggestion.rationale),
                                                            )
                                                            .when(
                                                                action_label != "Remove"
                                                                    && !suggestion
                                                                        .purpose
                                                                        .is_empty(),
                                                                |col| {
                                                                    col.child(
                                                                        div()
                                                                            .text_size(px(11.0))
                                                                            .text_color(
                                                                                Theme::text_subtle(),
                                                                            )
                                                                            .child(
                                                                                suggestion.purpose,
                                                                            ),
                                                                    )
                                                                },
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "apply-sub-suggestion-{index}"
                                                            )))
                                                            .flex_none()
                                                            .px(px(10.0))
                                                            .py(px(5.0))
                                                            .rounded(px(6.0))
                                                            .bg(Theme::sidebar_item_active())
                                                            .cursor_pointer()
                                                            .hover(|style| {
                                                                style.bg(
                                                                    Theme::composer_control_hover(),
                                                                )
                                                            })
                                                            .on_click(cx.listener(
                                                                move |app, _event, _window, cx| {
                                                                    app.apply_subagent_suggestion(
                                                                        index,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .text_size(px(11.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(Theme::text_primary())
                                                            .child("Apply"),
                                                    )
                                            },
                                        )),
                                )
                            }),
                    )
                })
                .child(
                    div()
                        .max_w(px(760.0))
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(Theme::text_primary())
                                        .child("Available Subagents"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(Theme::text_muted())
                                        .child("Define which subagents the orchestrator can dispatch and what each is used for."),
                                ),
                        )
                        .child(
                            div()
                                .p(px(14.0))
                                .rounded(px(10.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::composer_card_border())
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .w(px(210.0))
                                                .flex_none()
                                                .px(px(9.0))
                                                .py(px(6.0))
                                                .rounded(px(7.0))
                                                .bg(Theme::workspace_bg())
                                                .child(app.template_name_input.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px(px(9.0))
                                                .py(px(6.0))
                                                .rounded(px(7.0))
                                                .bg(Theme::workspace_bg())
                                                .child(app.template_purpose_input.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(9.0))
                                        .py(px(6.0))
                                        .rounded(px(7.0))
                                        .bg(Theme::workspace_bg())
                                        .child(app.template_prompt_input.clone()),
                                )
                                .child(
                                    div()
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
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .id("settings-template-kind-btn")
                                                        .px(px(9.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .bg(Theme::sidebar_item_active())
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            |app, _event, _window, cx| {
                                                                app.toggle_template_kind(cx);
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(Theme::text_secondary())
                                                        .child(format!("Default: {kind_label}")),
                                                )
                                                .child(
                                                    div()
                                                        .id("settings-template-model-btn")
                                                        .px(px(9.0))
                                                        .py(px(4.0))
                                                        .rounded(px(6.0))
                                                        .bg(Theme::sidebar_item_active())
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::composer_control_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            |app, _event, _window, cx| {
                                                                app.cycle_template_model(cx);
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(Theme::text_secondary())
                                                        .child(format!("Model: {model_label}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(editing_id.is_some(), |row| {
                                                    row.child(
                                                        div()
                                                            .id("settings-template-cancel-btn")
                                                            .px(px(10.0))
                                                            .py(px(5.0))
                                                            .rounded(px(7.0))
                                                            .cursor_pointer()
                                                            .hover(|style| {
                                                                style.bg(Theme::sidebar_item_hover())
                                                            })
                                                            .on_click(cx.listener(
                                                                |app, _event, _window, cx| {
                                                                    app.cancel_edit_subagent_template(cx);
                                                                },
                                                            ))
                                                            .text_size(px(12.0))
                                                            .text_color(Theme::text_muted())
                                                            .child("Cancel"),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id("settings-template-save-btn")
                                                        .px(px(12.0))
                                                        .py(px(5.0))
                                                        .rounded(px(7.0))
                                                        .bg(Theme::send_button_bg())
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::send_button_bg_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            |app, _event, _window, cx| {
                                                                app.save_subagent_template(cx);
                                                            },
                                                        ))
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(Theme::send_button_icon())
                                                        .child(if editing_id.is_some() {
                                                            "Save"
                                                        } else {
                                                            "Add subagent"
                                                        }),
                                                ),
                                        ),
                                ),
                        )
                        .children(templates.into_iter().map(|template| {
                            let edit_id = template.id.clone();
                            let delete_id = template.id.clone();
                            let model_tag = template
                                .model_id
                                .as_deref()
                                .and_then(|id| app.models.iter().find(|model| model.id == id))
                                .map(|model| model.name.clone())
                                .unwrap_or_else(|| "Active model".to_string());
                            div()
                                .px(px(14.0))
                                .py(px(11.0))
                                .rounded(px(10.0))
                                .bg(Theme::composer_card_bg())
                                .border_1()
                                .border_color(Theme::divider())
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .child(
                                    div()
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
                                                        .text_size(px(13.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(Theme::text_primary())
                                                        .child(template.name),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(1.0))
                                                        .rounded(px(5.0))
                                                        .bg(Theme::sidebar_item_active())
                                                        .text_size(px(10.5))
                                                        .text_color(Theme::text_muted())
                                                        .child(template.id),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(Theme::text_subtle())
                                                        .child(format!(
                                                            "{} · {model_tag}",
                                                            template.default_kind.label()
                                                        )),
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
                                                        .id(SharedString::from(format!(
                                                            "edit-tpl-{edit_id}"
                                                        )))
                                                        .px(px(8.0))
                                                        .py(px(3.0))
                                                        .rounded(px(5.0))
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::sidebar_item_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                app.edit_subagent_template(
                                                                    &edit_id,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(Theme::text_secondary())
                                                        .child("Edit"),
                                                )
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "delete-tpl-{delete_id}"
                                                        )))
                                                        .px(px(8.0))
                                                        .py(px(3.0))
                                                        .rounded(px(5.0))
                                                        .cursor_pointer()
                                                        .hover(|style| {
                                                            style.bg(Theme::sidebar_item_hover())
                                                        })
                                                        .on_click(cx.listener(
                                                            move |app, _event, _window, cx| {
                                                                app.delete_subagent_template(
                                                                    &delete_id,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .text_size(px(11.5))
                                                        .text_color(rgb(0xd45b5b))
                                                        .child("Remove"),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .line_height(px(17.5))
                                        .text_color(Theme::text_secondary())
                                        .child(template.purpose),
                                )
                                .when(!template.role_prompt.trim().is_empty(), |card| {
                                    card.child(
                                        div()
                                            .text_size(px(11.5))
                                            .line_height(px(16.0))
                                            .text_color(Theme::text_subtle())
                                            .child(template.role_prompt),
                                    )
                                })
                        })),
                )
                .child(
                    div()
                        .max_w(px(760.0))
                        .w_full()
                        .pt(px(12.0))
                        .border_t_1()
                        .border_color(Theme::divider())
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(18.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(Theme::text_muted())
                                .child(format!(
                                    "Permissions: {}",
                                    app.state.access_level.label()
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(Theme::text_muted())
                                .child(format!(
                                    "Reasoning: {}",
                                    app.state.reasoning_effort.label()
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(Theme::text_muted())
                                .child(format!("Remote access: {allowed_logins}")),
                        ),
                ),
        )
}
