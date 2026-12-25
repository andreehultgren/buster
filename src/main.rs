mod assets;
mod components;
mod theme;

use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, SystemMenuType, TitlebarOptions, WindowBounds,
    WindowOptions, actions, point, prelude::*, px, size,
};
use gpui_platform::application;

use crate::assets::BusterAssets;
use crate::components::text_input::{
    Backspace, Copy, Cut, Delete, DeleteToLineEnd, DeleteToLineStart, DeleteWordLeft,
    DeleteWordRight, Down, End, Home, InsertNewline, Left, LineEnd, LineStart, Paste, Redo, Right,
    SelectAll, SelectDown, SelectLeft, SelectLineEnd, SelectLineStart, SelectRight, SelectToEnd,
    SelectToStart, SelectUp, SelectWordLeft, SelectWordRight, ShowCharacterPalette, SubmitPrompt,
    Undo, Up, WordLeft, WordRight,
};
use crate::components::{
    BusterApp, CancelActiveTurn, ClosePopups, FocusComposer, NavigateBack, NavigateForward,
    NewChat, OpenSettings, SwitchToBrain, SwitchToChat, SwitchToGithub, SwitchToTickets,
    ToggleCommandPalette, ToggleRightPanel, ToggleSidebar,
};

actions!(buster_main, [Quit]);

fn main() {
    application().with_assets(BusterAssets).run(|cx: &mut App| {
        cx.on_action(|_: &Quit, cx| cx.quit());
        register_keybindings(cx);
        register_menus(cx);

        let window_bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(window_bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Buster".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(14.0), px(14.0))),
            }),
            window_min_size: Some(size(px(860.0), px(540.0))),
            ..Default::default()
        };

        let opening = cx.open_window(window_options, |_window, cx| cx.new(BusterApp::new));
        cx.spawn(async move |cx| {
            let window = opening.await?;
            cx.update(|cx| {
                let _ = window.update(cx, |app, window, cx| {
                    app.focus_composer(window, cx);
                });
                cx.activate(true);
            });
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);
    });
}

fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewChat, None),
        KeyBinding::new("cmd-k", ToggleCommandPalette, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-.", CancelActiveTurn, None),
        KeyBinding::new("cmd-l", FocusComposer, None),
        KeyBinding::new("cmd-1", SwitchToChat, None),
        KeyBinding::new("cmd-2", SwitchToGithub, None),
        KeyBinding::new("cmd-3", SwitchToTickets, None),
        KeyBinding::new("cmd-4", SwitchToBrain, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-shift-b", ToggleRightPanel, None),
        KeyBinding::new("cmd-[", NavigateBack, None),
        KeyBinding::new("cmd-]", NavigateForward, None),
        KeyBinding::new("escape", ClosePopups, None),
        KeyBinding::new("backspace", Backspace, Some("BusterTextInput")),
        KeyBinding::new("delete", Delete, Some("BusterTextInput")),
        KeyBinding::new("alt-backspace", DeleteWordLeft, Some("BusterTextInput")),
        KeyBinding::new("alt-delete", DeleteWordRight, Some("BusterTextInput")),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, Some("BusterTextInput")),
        KeyBinding::new("ctrl-u", DeleteToLineStart, Some("BusterTextInput")),
        KeyBinding::new("ctrl-k", DeleteToLineEnd, Some("BusterTextInput")),
        KeyBinding::new("cmd-delete", DeleteToLineEnd, Some("BusterTextInput")),
        KeyBinding::new("left", Left, Some("BusterTextInput")),
        KeyBinding::new("right", Right, Some("BusterTextInput")),
        KeyBinding::new("up", Up, Some("BusterTextInput")),
        KeyBinding::new("down", Down, Some("BusterTextInput")),
        KeyBinding::new("alt-left", WordLeft, Some("BusterTextInput")),
        KeyBinding::new("alt-right", WordRight, Some("BusterTextInput")),
        KeyBinding::new("cmd-left", LineStart, Some("BusterTextInput")),
        KeyBinding::new("cmd-right", LineEnd, Some("BusterTextInput")),
        KeyBinding::new("ctrl-a", LineStart, Some("BusterTextInput")),
        KeyBinding::new("ctrl-e", LineEnd, Some("BusterTextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("BusterTextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("BusterTextInput")),
        KeyBinding::new("shift-up", SelectUp, Some("BusterTextInput")),
        KeyBinding::new("shift-down", SelectDown, Some("BusterTextInput")),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some("BusterTextInput")),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some("BusterTextInput")),
        KeyBinding::new("cmd-shift-left", SelectLineStart, Some("BusterTextInput")),
        KeyBinding::new("cmd-shift-right", SelectLineEnd, Some("BusterTextInput")),
        KeyBinding::new("cmd-shift-up", SelectToStart, Some("BusterTextInput")),
        KeyBinding::new("cmd-shift-down", SelectToEnd, Some("BusterTextInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("BusterTextInput")),
        KeyBinding::new("cmd-z", Undo, Some("BusterTextInput")),
        KeyBinding::new("cmd-shift-z", Redo, Some("BusterTextInput")),
        KeyBinding::new("cmd-c", Copy, Some("BusterTextInput")),
        KeyBinding::new("cmd-x", Cut, Some("BusterTextInput")),
        KeyBinding::new("cmd-v", Paste, Some("BusterTextInput")),
        KeyBinding::new("home", Home, Some("BusterTextInput")),
        KeyBinding::new("end", End, Some("BusterTextInput")),
        KeyBinding::new("cmd-up", Home, Some("BusterTextInput")),
        KeyBinding::new("cmd-down", End, Some("BusterTextInput")),
        KeyBinding::new("shift-enter", InsertNewline, Some("BusterTextInput")),
        KeyBinding::new("alt-enter", InsertNewline, Some("BusterTextInput")),
        KeyBinding::new("enter", SubmitPrompt, Some("BusterTextInput")),
        KeyBinding::new(
            "ctrl-cmd-space",
            ShowCharacterPalette,
            Some("BusterTextInput"),
        ),
    ]);
}

fn register_menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Buster").items([
            MenuItem::action("Settings...", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Quit Buster", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("New Project", NewChat)]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Cut", Cut),
            MenuItem::action("Copy", Copy),
            MenuItem::action("Paste", Paste),
            MenuItem::action("Select All", SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Quick Switcher", ToggleCommandPalette),
            MenuItem::separator(),
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Inspector", ToggleRightPanel),
            MenuItem::separator(),
            MenuItem::action("Back", NavigateBack),
            MenuItem::action("Forward", NavigateForward),
        ]),
    ]);
}
