use iced::border;
use iced::font::{Font, Weight};
use iced::theme::Palette;
use iced::widget::{button, container, scrollable, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

// Embedded Plus Jakarta Sans weights so typography stays crisp, warm, and identical on any machine.
pub const FONT_REGULAR_BYTES: &[u8] =
    include_bytes!("../../assets/fonts/PlusJakartaSans-Regular.ttf");
pub const FONT_MEDIUM_BYTES: &[u8] =
    include_bytes!("../../assets/fonts/PlusJakartaSans-Medium.ttf");
pub const FONT_SEMIBOLD_BYTES: &[u8] =
    include_bytes!("../../assets/fonts/PlusJakartaSans-SemiBold.ttf");
pub const FONT_BOLD_BYTES: &[u8] = include_bytes!("../../assets/fonts/PlusJakartaSans-Bold.ttf");

pub const FONT_REGULAR: Font = Font {
    weight: Weight::Normal,
    ..Font::with_name("Plus Jakarta Sans")
};
pub const FONT_MEDIUM: Font = Font {
    weight: Weight::Medium,
    ..Font::with_name("Plus Jakarta Sans")
};
pub const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::with_name("Plus Jakarta Sans")
};
pub const FONT_BOLD: Font = Font {
    weight: Weight::Bold,
    ..Font::with_name("Plus Jakarta Sans")
};

// --- Five-Figure Agency Daylight Color System (WCAG AA/AAA verified) ---

/// Warm architectural porcelain backdrop
pub const BG: Color = Color::from_rgb(246.0 / 255.0, 246.0 / 255.0, 243.0 / 255.0);
/// Elevated card and header pure white
pub const SURFACE: Color = Color::from_rgb(1.0, 1.0, 1.0);
/// Subtle highlighted editorial surface (Guide card, telemetry sparkline bed)
pub const SURFACE_SUBTLE: Color = Color::from_rgb(250.0 / 255.0, 250.0 / 255.0, 247.0 / 255.0);
/// Soft stone input & well interior
pub const SURFACE_TINTED: Color = Color::from_rgb(238.0 / 255.0, 238.0 / 255.0, 232.0 / 255.0);

/// Crisp hairline structural perimeter
pub const BORDER: Color = Color::from_rgb(225.0 / 255.0, 224.0 / 255.0, 217.0 / 255.0);
/// Emphasized interactive perimeter
pub const BORDER_STRONG: Color = Color::from_rgb(198.0 / 255.0, 197.0 / 255.0, 189.0 / 255.0);
/// Integrated outer window border outline (replaces Windows accent tint)
pub const WINDOW_OUTLINE: Color = Color::from_rgb(212.0 / 255.0, 211.0 / 255.0, 204.0 / 255.0);

/// Primary warm charcoal ink (~15.5:1 on WHITE)
pub const INK: Color = Color::from_rgb(22.0 / 255.0, 22.0 / 255.0, 21.0 / 255.0);
/// Secondary editorial slate (~7.1:1 on WHITE)
pub const INK_SECONDARY: Color = Color::from_rgb(87.0 / 255.0, 86.0 / 255.0, 80.0 / 255.0);
/// Quiet supporting caption ash (~4.8:1 on WHITE)
pub const INK_MUTED: Color = Color::from_rgb(115.0 / 255.0, 114.0 / 255.0, 107.0 / 255.0);
pub const WHITE: Color = Color::WHITE;

/// Architectural cobalt primary action & focus accent
pub const COBALT: Color = Color::from_rgb(29.0 / 255.0, 78.0 / 255.0, 216.0 / 255.0);
pub const COBALT_HOVER: Color = Color::from_rgb(30.0 / 255.0, 64.0 / 255.0, 175.0 / 255.0);
pub const COBALT_PRESSED: Color = Color::from_rgb(30.0 / 255.0, 58.0 / 255.0, 138.0 / 255.0);
pub const COBALT_SOFT: Color = Color::from_rgb(239.0 / 255.0, 244.0 / 255.0, 1.0);
pub const COBALT_BORDER: Color = Color::from_rgb(191.0 / 255.0, 219.0 / 255.0, 254.0 / 255.0);

/// Architectural deep sage for reclaimed disk space & completion
pub const SAGE: Color = Color::from_rgb(15.0 / 255.0, 118.0 / 255.0, 110.0 / 255.0);
pub const SAGE_SOFT: Color = Color::from_rgb(236.0 / 255.0, 253.0 / 255.0, 245.0 / 255.0);

/// Warm crimson for Stop / Error / Window close hover
pub const CRIMSON: Color = Color::from_rgb(185.0 / 255.0, 28.0 / 255.0, 28.0 / 255.0);
pub const CRIMSON_SOFT: Color = Color::from_rgb(254.0 / 255.0, 242.0 / 255.0, 242.0 / 255.0);

/// DWM COLORREF (0x00BBGGRR) matching WINDOW_OUTLINE (#D4D3CC)
#[cfg(windows)]
pub const DWM_BORDER_COLORREF: u32 = 0x00CC_D3D4;

pub fn streamzip_theme() -> Theme {
    Theme::custom(
        "StreamZip Daylight",
        Palette {
            background: BG,
            text: INK,
            primary: COBALT,
            success: SAGE,
            warning: COBALT,
            danger: CRIMSON,
        },
    )
}

#[inline]
pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[inline]
pub fn with_alpha(c: Color, alpha: f32) -> Color {
    Color {
        a: (c.a * alpha).clamp(0.0, 1.0),
        ..c
    }
}

// --- Window Shell & Editorial Containers ---

pub fn window_frame_shell(draw_inner_border: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: Some(INK),
        background: Some(Background::Color(BG)),
        border: if !draw_inner_border {
            Border::default()
        } else {
            Border {
                color: WINDOW_OUTLINE,
                width: 1.0,
                radius: border::radius(0.0),
            }
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn titlebar_shell(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(INK),
        background: Some(Background::Color(SURFACE)),
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn hairline_divider(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: None,
        background: Some(Background::Color(BORDER)),
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn card_surface(theme: &Theme) -> container::Style {
    card_surface_alpha(1.0)(theme)
}

pub fn card_surface_alpha(alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let a = alpha.clamp(0.0, 1.0);
        container::Style {
            text_color: Some(with_alpha(INK, a)),
            background: Some(Background::Color(with_alpha(SURFACE, a))),
            border: Border {
                color: with_alpha(BORDER, a),
                width: 1.0,
                radius: border::radius(12.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(22.0 / 255.0, 22.0 / 255.0, 21.0 / 255.0, 0.04 * a),
                offset: Vector::new(0.0, 4.0 * a),
                blur_radius: 16.0 * a,
            },
            snap: true,
        }
    }
}

pub fn subtle_surface(theme: &Theme) -> container::Style {
    subtle_surface_alpha(1.0)(theme)
}

pub fn subtle_surface_alpha(alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let a = alpha.clamp(0.0, 1.0);
        container::Style {
            text_color: Some(with_alpha(INK, a)),
            background: Some(Background::Color(with_alpha(SURFACE_SUBTLE, a))),
            border: Border {
                color: with_alpha(BORDER, a),
                width: 1.0,
                radius: border::radius(10.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn guide_accent_strip_alpha(alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: None,
        background: Some(Background::Color(with_alpha(COBALT, alpha.clamp(0.0, 1.0)))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(2.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn tab_well(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(INK),
        background: Some(Background::Color(SURFACE_TINTED)),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: border::radius(10.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn dropzone_surface(
    hover_t: f32,
    file_drag_over: bool,
    has_selection: bool,
) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        let drag_t = if file_drag_over { 1.0 } else { 0.0 };
        let t = hover_t.max(drag_t).clamp(0.0, 1.0);

        let base_bg = if has_selection {
            lerp_color(SURFACE_SUBTLE, COBALT_SOFT, 0.55)
        } else {
            SURFACE_SUBTLE
        };
        let target_bg = if file_drag_over {
            COBALT_SOFT
        } else {
            lerp_color(SURFACE_TINTED, COBALT_SOFT, 0.45)
        };
        let bg = lerp_color(base_bg, target_bg, t);

        let base_border = if has_selection {
            COBALT_BORDER
        } else {
            BORDER_STRONG
        };
        let border_col = lerp_color(base_border, COBALT, t);

        container::Style {
            text_color: Some(INK),
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_col,
                width: if file_drag_over { 1.5 } else { 1.0 },
                radius: border::radius(10.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn notice_banner(color: Color, bg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        text_color: Some(color),
        background: Some(Background::Color(bg)),
        border: Border {
            color: with_alpha(color, 0.28),
            width: 1.0,
            radius: border::radius(10.0),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

// --- Animated Interactive Styles ---

pub fn cta_primary(hover_t: f32, enabled: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        if !enabled {
            return button::Style {
                background: Some(Background::Color(SURFACE_TINTED)),
                text_color: INK_MUTED,
                border: Border {
                    color: BORDER,
                    width: 1.0,
                    radius: border::radius(9.0),
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let pressed = matches!(status, button::Status::Pressed);
        let t = hover_t.clamp(0.0, 1.0);
        let fill = if pressed {
            COBALT_PRESSED
        } else {
            lerp_color(COBALT, COBALT_HOVER, t)
        };

        button::Style {
            background: Some(Background::Color(fill)),
            text_color: WHITE,
            border: Border {
                color: fill,
                width: 1.0,
                radius: border::radius(9.0),
            },
            shadow: Shadow {
                color: with_alpha(COBALT, if pressed { 0.08 } else { 0.16 + 0.08 * t }),
                offset: Vector::new(0.0, if pressed { 1.0 } else { 4.0 }),
                blur_radius: if pressed { 4.0 } else { 14.0 + 4.0 * t },
            },
            snap: true,
        }
    }
}

pub fn cta_danger(hover_t: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let pressed = matches!(status, button::Status::Pressed);
        let t = if pressed { 0.35 } else { hover_t.clamp(0.0, 1.0) };
        let bg = lerp_color(CRIMSON_SOFT, lerp_color(CRIMSON_SOFT, CRIMSON, 0.14), t);
        let stroke = lerp_color(with_alpha(CRIMSON, 0.40), CRIMSON, t);

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: CRIMSON,
            border: Border {
                color: stroke,
                width: 1.0,
                radius: border::radius(9.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn secondary_pill(
    hover_t: f32,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    secondary_pill_alpha(hover_t, selected, 1.0)
}

pub fn secondary_pill_alpha(
    hover_t: f32,
    selected: bool,
    alpha: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let pressed = matches!(status, button::Status::Pressed);
        let disabled = matches!(status, button::Status::Disabled);
        let a = alpha.clamp(0.0, 1.0);
        if disabled {
            return button::Style {
                background: Some(Background::Color(with_alpha(SURFACE_SUBTLE, a))),
                text_color: with_alpha(INK_MUTED, a),
                border: Border {
                    color: with_alpha(BORDER, a),
                    width: 1.0,
                    radius: border::radius(8.0),
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }

        let t = if pressed { 0.1 } else { hover_t.clamp(0.0, 1.0) };
        let bg = if selected {
            lerp_color(COBALT_SOFT, lerp_color(COBALT_SOFT, COBALT, 0.10), t)
        } else {
            lerp_color(SURFACE, SURFACE_TINTED, t)
        };
        let border_col = if selected {
            lerp_color(COBALT_BORDER, COBALT, t * 0.65)
        } else {
            lerp_color(BORDER, BORDER_STRONG, t)
        };
        let fg = if selected {
            COBALT
        } else {
            lerp_color(INK_SECONDARY, INK, t)
        };

        button::Style {
            background: Some(Background::Color(with_alpha(bg, a))),
            text_color: with_alpha(fg, a),
            border: Border {
                color: with_alpha(border_col, a),
                width: 1.0,
                radius: border::radius(8.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn topbar_link(
    hover_t: f32,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let pressed = matches!(status, button::Status::Pressed);
        let t = if pressed { 0.2 } else { hover_t.clamp(0.0, 1.0) };
        let bg = if active {
            lerp_color(COBALT_SOFT, lerp_color(COBALT_SOFT, COBALT, 0.12), t)
        } else {
            with_alpha(SURFACE_TINTED, t)
        };
        let fg = if active {
            COBALT
        } else {
            lerp_color(INK_SECONDARY, INK, t)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if active {
                    COBALT_BORDER
                } else {
                    with_alpha(COBALT_BORDER, 0.0)
                },
                width: if active { 1.0 } else { 0.0 },
                radius: border::radius(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn window_control_btn(
    hover_t: f32,
    is_close: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let pressed = matches!(status, button::Status::Pressed);
        let t = if pressed { 0.85 } else { hover_t.clamp(0.0, 1.0) };
        let bg = if is_close {
            with_alpha(CRIMSON_SOFT, t)
        } else {
            with_alpha(SURFACE_TINTED, t)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if is_close {
                lerp_color(INK_SECONDARY, CRIMSON, t)
            } else {
                lerp_color(INK_SECONDARY, INK, t)
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn transparent_tab_button(
    selected: bool,
    hover_t: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let disabled = matches!(status, button::Status::Disabled);
        let text_color = if disabled {
            INK_MUTED
        } else if selected {
            INK
        } else {
            lerp_color(INK_MUTED, INK, hover_t.clamp(0.0, 1.0))
        };
        button::Style {
            background: None,
            text_color,
            border: Border::default(),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

// --- Inputs, Editors, Scrollables ---

pub fn light_input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    light_input_alpha(1.0)(theme, status)
}

pub fn light_input_alpha(
    alpha: f32,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, status| {
        let a = alpha.clamp(0.0, 1.0);
        let (bg, border_col) = match status {
            text_input::Status::Active => (SURFACE_SUBTLE, BORDER),
            text_input::Status::Hovered => (SURFACE, BORDER_STRONG),
            text_input::Status::Focused { .. } => (SURFACE, COBALT),
            text_input::Status::Disabled => (SURFACE_TINTED, BORDER),
        };
        text_input::Style {
            background: Background::Color(with_alpha(bg, a)),
            border: Border {
                color: with_alpha(border_col, a),
                width: 1.0,
                radius: border::radius(8.0),
            },
            icon: with_alpha(INK_MUTED, a),
            placeholder: with_alpha(INK_MUTED, a),
            value: with_alpha(INK, a),
            selection: with_alpha(COBALT, 0.18 * a),
        }
    }
}

pub fn light_editor(_theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let (bg, border_col) = match status {
        text_editor::Status::Active => (SURFACE_SUBTLE, BORDER),
        text_editor::Status::Hovered => (SURFACE, BORDER_STRONG),
        text_editor::Status::Focused { .. } => (SURFACE, COBALT),
        text_editor::Status::Disabled => (SURFACE_TINTED, BORDER),
    };
    text_editor::Style {
        background: Background::Color(bg),
        border: Border {
            color: border_col,
            width: 1.0,
            radius: border::radius(9.0),
        },
        placeholder: INK_MUTED,
        value: INK,
        selection: with_alpha(COBALT, 0.18),
    }
}

pub fn light_scrollable(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let scroller_hovered = matches!(
        status,
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered: true,
            ..
        } | scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged: true,
            ..
        }
    );

    let rail = scrollable::Rail {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(if scroller_hovered {
                BORDER_STRONG
            } else {
                BORDER
            }),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(4.0),
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(SURFACE),
            border: Border {
                color: BORDER_STRONG,
                width: 1.0,
                radius: border::radius(6.0),
            },
            shadow: Shadow::default(),
            icon: INK_SECONDARY,
        },
    }
}
