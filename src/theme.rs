use gpui::{BoxShadow, Hsla, Pixels, point, px, rgb, rgba};

pub struct Theme;

impl Theme {
    pub const SIDEBAR_WIDTH: Pixels = px(252.0);
    pub const RIGHT_PANEL_WIDTH: Pixels = px(280.0);
    pub const TITLEBAR_HEIGHT: Pixels = px(40.0);
    pub const COMPOSER_MAX_WIDTH: Pixels = px(700.0);

    pub fn workspace_bg() -> Hsla {
        rgb(0x141414).into()
    }

    pub fn sidebar_bg() -> Hsla {
        rgb(0x1b1b1b).into()
    }

    pub fn right_panel_bg() -> Hsla {
        rgb(0x181818).into()
    }

    pub fn divider() -> Hsla {
        rgb(0x262626).into()
    }

    pub fn sidebar_item_hover() -> Hsla {
        rgb(0x242424).into()
    }

    pub fn sidebar_item_active() -> Hsla {
        rgb(0x2b2b2b).into()
    }

    pub fn composer_tray_bg() -> Hsla {
        rgb(0x1f1f1f).into()
    }

    pub fn composer_tray_border() -> Hsla {
        rgb(0x2b2b2b).into()
    }

    pub fn composer_card_bg() -> Hsla {
        rgb(0x262626).into()
    }

    pub fn composer_card_border() -> Hsla {
        rgb(0x363636).into()
    }

    pub fn composer_control_hover() -> Hsla {
        rgb(0x323232).into()
    }

    pub fn text_primary() -> Hsla {
        rgb(0xebebeb).into()
    }

    pub fn text_secondary() -> Hsla {
        rgb(0xc8c8c8).into()
    }

    pub fn text_muted() -> Hsla {
        rgb(0x8a8a8a).into()
    }

    pub fn text_subtle() -> Hsla {
        rgb(0x636363).into()
    }

    pub fn text_disabled() -> Hsla {
        rgb(0x4b4b4b).into()
    }

    pub fn icon_default() -> Hsla {
        rgb(0x949494).into()
    }

    pub fn icon_hover() -> Hsla {
        rgb(0xe5e5e5).into()
    }

    pub fn logo_stroke() -> Hsla {
        rgb(0x5b5b5b).into()
    }

    pub fn underline_muted() -> Hsla {
        rgb(0x6b6b6b).into()
    }

    pub fn accent_access() -> Hsla {
        rgb(0xd46b38).into()
    }

    pub fn accent_caution() -> Hsla {
        rgb(0xd2a447).into()
    }

    pub fn accent_readonly() -> Hsla {
        rgb(0x7d9fc4).into()
    }

    pub fn send_button_bg() -> Hsla {
        rgb(0xf2f2f2).into()
    }

    pub fn send_button_bg_hover() -> Hsla {
        rgb(0xffffff).into()
    }

    pub fn send_button_icon() -> Hsla {
        rgb(0x141414).into()
    }

    pub fn user_bubble_bg() -> Hsla {
        rgb(0x252525).into()
    }

    pub fn selection_bg() -> Hsla {
        rgba(0x4d7cc455).into()
    }

    pub fn composer_shadow() -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: rgba(0x00000059).into(),
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(24.0),
            spread_radius: px(-2.0),
            inset: false,
        }]
    }
}
