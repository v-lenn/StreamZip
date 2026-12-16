use iced::alignment::Vertical;
use iced::border;
use iced::mouse::{self, Interaction};
use iced::widget::{
    button, canvas, column, container, mouse_area, row, scrollable, space, stack, text,
    text_editor, text_input, Space,
};
use iced::window::Direction;
use iced::{Color, Element, Length, Padding, Point, Rectangle, Renderer, Size, Theme};

use crate::config::LaunchMode;
use crate::download;
use crate::pipeline;
use crate::ui::AppPhase;

use super::guide;
use super::motion::{ControlId, SparklineHistory};
use super::smooth_scroll::smooth_scroll;
use super::theme::{
    card_surface, card_surface_alpha, cta_danger, cta_primary, dropzone_surface,
    guide_accent_strip_alpha, hairline_divider, lerp_color, light_editor, light_input,
    light_input_alpha, light_scrollable, notice_banner, secondary_pill, secondary_pill_alpha,
    subtle_surface, subtle_surface_alpha, tab_well, titlebar_shell, topbar_link,
    transparent_tab_button, window_control_btn, window_frame_shell, with_alpha, BORDER,
    BORDER_STRONG, COBALT, COBALT_SOFT, CRIMSON, CRIMSON_SOFT, FONT_BOLD, FONT_MEDIUM,
    FONT_REGULAR, FONT_SEMIBOLD, INK, INK_MUTED, INK_SECONDARY, SAGE, SAGE_SOFT, SURFACE,
    SURFACE_SUBTLE, SURFACE_TINTED, WHITE,
};
use super::{
    logs_scroll_id, main_scroll_id, AppPage, InputTab, JobStatusSnapshot, LiveSnapshot, Message,
    StreamZipGui,
};

fn interactive<'a>(
    content: impl Into<Element<'a, Message>>,
    id: ControlId,
) -> Element<'a, Message> {
    mouse_area(content)
        .on_enter(Message::HoverControl(id, true))
        .on_exit(Message::HoverControl(id, false))
        .interaction(Interaction::Pointer)
        .into()
}

pub fn render_app(app: &StreamZipGui) -> Element<'_, Message> {
    let titlebar = render_titlebar(app);
    let body = render_workspace_body(app);

    let window_inner = column![
        titlebar,
        container(Space::new().height(1).width(Length::Fill))
            .width(Length::Fill)
            .style(hairline_divider),
        body,
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let framed: Element<'_, Message> = if app.window_maximized {
        window_inner.into()
    } else {
        let top_edge = row![
            resize_handle(
                Direction::NorthWest,
                Interaction::ResizingDiagonallyDown,
                10.0,
                5.0
            ),
            resize_handle_fill_w(Direction::North, Interaction::ResizingVertically, 5.0),
            resize_handle(
                Direction::NorthEast,
                Interaction::ResizingDiagonallyUp,
                10.0,
                5.0
            ),
        ]
        .width(Length::Fill);

        let middle = row![
            resize_handle_fill_h(Direction::West, Interaction::ResizingHorizontally, 5.0),
            container(window_inner)
                .width(Length::Fill)
                .height(Length::Fill),
            resize_handle_fill_h(Direction::East, Interaction::ResizingHorizontally, 5.0),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        let bottom_edge = row![
            resize_handle(
                Direction::SouthWest,
                Interaction::ResizingDiagonallyUp,
                10.0,
                5.0
            ),
            resize_handle_fill_w(Direction::South, Interaction::ResizingVertically, 5.0),
            resize_handle(
                Direction::SouthEast,
                Interaction::ResizingDiagonallyDown,
                10.0,
                5.0
            ),
        ]
        .width(Length::Fill);

        column![top_edge, middle, bottom_edge]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    container(framed)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(window_frame_shell(!app.window_maximized && !app.dwm_border_applied))
        .into()
}

fn resize_handle<'a>(
    dir: Direction,
    cursor: Interaction,
    w: f32,
    h: f32,
) -> Element<'a, Message> {
    mouse_area(Space::new().width(w).height(h))
        .interaction(cursor)
        .on_press(Message::DragResizeWindow(dir))
        .into()
}

fn resize_handle_fill_w<'a>(dir: Direction, cursor: Interaction, h: f32) -> Element<'a, Message> {
    mouse_area(Space::new().width(Length::Fill).height(h))
        .interaction(cursor)
        .on_press(Message::DragResizeWindow(dir))
        .into()
}

fn resize_handle_fill_h<'a>(dir: Direction, cursor: Interaction, w: f32) -> Element<'a, Message> {
    mouse_area(Space::new().width(w).height(Length::Fill))
        .interaction(cursor)
        .on_press(Message::DragResizeWindow(dir))
        .into()
}

// --- Custom Integrated Titlebar & Window Controls ---

struct BrandMarkCanvas;

impl canvas::Program<Message> for BrandMarkCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;

        let outer = canvas::Path::rounded_rectangle(
            Point::new(1.5, 2.5),
            Size::new(w - 3.0, h - 5.0),
            border::radius(4.5),
        );
        frame.fill(&outer, COBALT_SOFT);
        frame.stroke(
            &outer,
            canvas::Stroke::default()
                .with_color(COBALT)
                .with_width(1.4),
        );

        let stream_arrow = canvas::Path::new(|b| {
            let cx = w * 0.5;
            let cy = h * 0.5;
            b.move_to(Point::new(cx - 3.5, cy - 2.5));
            b.line_to(Point::new(cx, cy + 1.0));
            b.line_to(Point::new(cx + 3.5, cy - 2.5));
            b.move_to(Point::new(cx - 3.5, cy + 2.5));
            b.line_to(Point::new(cx + 3.5, cy + 2.5));
        });
        frame.stroke(
            &stream_arrow,
            canvas::Stroke::default()
                .with_color(COBALT)
                .with_width(1.5),
        );

        vec![frame.into_geometry()]
    }
}

#[derive(Debug, Clone, Copy)]
enum WinGlyph {
    Minimize,
    Maximize { restored: bool },
    Close,
}

struct WindowControlGlyph {
    glyph: WinGlyph,
    color: Color,
}

impl canvas::Program<Message> for WindowControlGlyph {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let cx = bounds.width * 0.5;
        let cy = bounds.height * 0.5;
        let stroke = canvas::Stroke::default()
            .with_color(self.color)
            .with_width(1.25);

        match self.glyph {
            WinGlyph::Minimize => {
                let line = canvas::Path::line(Point::new(cx - 4.5, cy), Point::new(cx + 4.5, cy));
                frame.stroke(&line, stroke);
            }
            WinGlyph::Maximize { restored: false } => {
                let rect = canvas::Path::rounded_rectangle(
                    Point::new(cx - 4.5, cy - 4.5),
                    Size::new(9.0, 9.0),
                    border::radius(1.5),
                );
                frame.stroke(&rect, stroke);
            }
            WinGlyph::Maximize { restored: true } => {
                let front = canvas::Path::rounded_rectangle(
                    Point::new(cx - 4.5, cy - 2.5),
                    Size::new(7.0, 7.0),
                    border::radius(1.2),
                );
                frame.stroke(&front, stroke);
                let back = canvas::Path::new(|b| {
                    b.move_to(Point::new(cx - 2.5, cy - 2.5));
                    b.line_to(Point::new(cx - 2.5, cy - 4.5));
                    b.line_to(Point::new(cx + 4.5, cy - 4.5));
                    b.line_to(Point::new(cx + 4.5, cy + 2.5));
                    b.line_to(Point::new(cx + 2.5, cy + 2.5));
                });
                frame.stroke(&back, stroke);
            }
            WinGlyph::Close => {
                let x_path = canvas::Path::new(|b| {
                    b.move_to(Point::new(cx - 4.2, cy - 4.2));
                    b.line_to(Point::new(cx + 4.2, cy + 4.2));
                    b.move_to(Point::new(cx + 4.2, cy - 4.2));
                    b.line_to(Point::new(cx - 4.2, cy + 4.2));
                });
                frame.stroke(&x_path, stroke);
            }
        }

        vec![frame.into_geometry()]
    }
}

fn render_titlebar(app: &StreamZipGui) -> Element<'_, Message> {
    let brand = row![
        canvas(BrandMarkCanvas)
            .width(Length::Fixed(20.0))
            .height(Length::Fixed(20.0)),
        text("StreamZip").size(15).font(FONT_BOLD).color(INK),
        text("Space-saving unpacker")
            .size(12.5)
            .font(FONT_REGULAR)
            .color(INK_MUTED),
    ]
    .spacing(10)
    .align_y(Vertical::Center);

    let drag_strip = mouse_area(
        row![brand, space::horizontal()]
            .padding([0, 6])
            .width(Length::Fill)
            .height(Length::Fixed(42.0))
            .align_y(Vertical::Center),
    )
    .on_press(Message::DragWindow)
    .on_double_click(Message::ToggleMaximize);

    let in_guide = app.active_page == AppPage::GuideFaq;
    let guide_active = app.guide_open && !in_guide;
    let guide_hover = app.motion.hover(ControlId::ToggleGuide);
    let guide_btn = interactive(
        button(
            text(if guide_active {
                "Hide Guide"
            } else {
                "How It Works"
            })
            .size(12.5)
            .font(FONT_MEDIUM),
        )
        .padding([6, 12])
        .style(topbar_link(guide_hover, guide_active))
        .on_press(Message::ToggleGuide),
        ControlId::ToggleGuide,
    );

    let prefs_hover = app.motion.hover(ControlId::TogglePrefs);
    let prefs_btn = interactive(
        button(text("Preferences").size(12.5).font(FONT_MEDIUM))
            .padding([6, 12])
            .style(topbar_link(prefs_hover, app.prefs_open && !in_guide))
            .on_press(Message::TogglePreferences),
        ControlId::TogglePrefs,
    );

    let term_hover = app.motion.hover(ControlId::SwitchTerminal);
    let term_btn = interactive(
        button(text("Terminal View").size(12.5).font(FONT_MEDIUM))
            .padding([6, 12])
            .style(topbar_link(term_hover, false))
            .on_press(Message::SwitchToTerminalMode),
        ControlId::SwitchTerminal,
    );

    let min_hover = app.motion.hover(ControlId::WinMinimize);
    let min_btn = interactive(
        button(
            canvas(WindowControlGlyph {
                glyph: WinGlyph::Minimize,
                color: lerp_color(INK_SECONDARY, INK, min_hover),
            })
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0)),
        )
        .padding([7, 10])
        .style(window_control_btn(min_hover, false))
        .on_press(Message::MinimizeWindow),
        ControlId::WinMinimize,
    );

    let max_hover = app.motion.hover(ControlId::WinMaximize);
    let max_btn = interactive(
        button(
            canvas(WindowControlGlyph {
                glyph: WinGlyph::Maximize {
                    restored: app.window_maximized,
                },
                color: lerp_color(INK_SECONDARY, INK, max_hover),
            })
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0)),
        )
        .padding([7, 10])
        .style(window_control_btn(max_hover, false))
        .on_press(Message::ToggleMaximize),
        ControlId::WinMaximize,
    );

    let close_hover = app.motion.hover(ControlId::WinClose);
    let close_btn = interactive(
        button(
            canvas(WindowControlGlyph {
                glyph: WinGlyph::Close,
                color: lerp_color(INK_SECONDARY, CRIMSON, close_hover),
            })
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0)),
        )
        .padding([7, 10])
        .style(window_control_btn(close_hover, true))
        .on_press(Message::RequestCloseWindow),
        ControlId::WinClose,
    );

    let sep = container(Space::new().width(1).height(18)).style(hairline_divider);

    container(
        row![
            drag_strip,
            row![guide_btn, prefs_btn, term_btn]
                .spacing(4)
                .align_y(Vertical::Center),
            sep,
            row![min_btn, max_btn, close_btn]
                .spacing(2)
                .align_y(Vertical::Center),
        ]
        .spacing(10)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .padding(Padding {
            top: 2.0,
            right: 10.0,
            bottom: 2.0,
            left: 16.0,
        }),
    )
    .width(Length::Fill)
    .height(Length::Fixed(46.0))
    .style(titlebar_shell)
    .into()
}

// --- Workspace Body (Smooth Scrolled) ---

fn render_workspace_body(app: &StreamZipGui) -> Element<'_, Message> {
    let p = app.motion.page_blend.value.clamp(0.0, 1.0);
    let page_inner: Element<'_, Message> = match app.active_page {
        AppPage::GuideFaq => guide::render_guide_page(app),
        AppPage::Unpacker => render_unpacker_page(app),
    };

    // Subtle upward settle when switching pages (Unpacker <-> Guide & FAQ)
    let settled_page = column![
        Space::new().height(((1.0 - p) * 14.0).max(0.0)),
        page_inner,
    ]
    .width(Length::Fill);

    let main_scroll = scrollable(
        container(settled_page)
            .width(Length::Fill)
            .center_x(Length::Fill),
    )
    .id(main_scroll_id())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(light_scrollable);

    let intercept = match app.active_page {
        AppPage::GuideFaq => true,
        AppPage::Unpacker => !app.logs_hovered && !app.editor_hovered,
    };

    let scrolled = smooth_scroll(main_scroll, intercept, Message::WheelMain);

    if p < 0.995 {
        let overlay_alpha = (1.0 - p).clamp(0.0, 1.0);
        let curtain = container(Space::new().width(Length::Fill).height(Length::Fill)).style(
            move |_theme| container::Style {
                background: Some(iced::Background::Color(with_alpha(
                    super::theme::BG,
                    overlay_alpha,
                ))),
                ..Default::default()
            },
        );
        stack![scrolled, curtain].width(Length::Fill).height(Length::Fill).into()
    } else {
        scrolled
    }
}

fn render_unpacker_page(app: &StreamZipGui) -> Element<'_, Message> {
    let mut stack_col = column![].spacing(0).width(Length::Fill);

    if app.close_confirm {
        stack_col = stack_col
            .push(render_close_confirm_banner(app))
            .push(Space::new().height(14.0));
    }

    if app.motion.guide_open.value > 0.003 {
        let t = app.motion.guide_open.value.clamp(0.0, 1.0);
        stack_col = stack_col
            .push(render_guide_drawer(app, t))
            .push(Space::new().height(14.0 * t));
    }

    if app.motion.prefs_open.value > 0.003 {
        let t = app.motion.prefs_open.value.clamp(0.0, 1.0);
        stack_col = stack_col
            .push(render_preferences_drawer(app, t))
            .push(Space::new().height(14.0 * t));
    }

    let left_col = render_setup_column(app);
    let right_col = render_progress_column(app);

    let columns = row![
        container(left_col).width(Length::FillPortion(12)),
        container(right_col).width(Length::FillPortion(9)),
    ]
    .spacing(16)
    .width(Length::Fill)
    .align_y(Vertical::Top);

    stack_col = stack_col.push(columns);

    container(stack_col)
        .width(Length::Fill)
        .max_width(1240.0)
        .padding(Padding {
            top: 18.0,
            right: 22.0,
            bottom: 22.0,
            left: 22.0,
        })
        .into()
}

fn render_close_confirm_banner(app: &StreamZipGui) -> Element<'_, Message> {
    let cancel_hover = app.motion.hover(ControlId::CancelAction);
    let keep_hover = app.motion.hover(ControlId::BrowseOutput);

    container(
        row![
            text("Files are currently downloading or unpacking. Stop before closing?")
                .size(13)
                .font(FONT_MEDIUM)
                .color(CRIMSON),
            space::horizontal(),
            button(text("Keep Running").size(12.5).font(FONT_MEDIUM))
                .padding([6, 14])
                .style(secondary_pill(keep_hover, false))
                .on_press(Message::DismissClosePrompt),
            button(text("Stop & Close").size(12.5).font(FONT_SEMIBOLD))
                .padding([6, 14])
                .style(cta_danger(cancel_hover))
                .on_press(Message::ConfirmCancelAndQuit),
        ]
        .spacing(10)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([10, 16])
    .style(notice_banner(CRIMSON, CRIMSON_SOFT))
    .into()
}

// --- Compact Highlighted Intro Strip (Links straight to Full Guide & FAQ) ---

fn render_guide_drawer<'a>(app: &StreamZipGui, t: f32) -> Element<'a, Message> {
    let full_h = 186.0;
    let cur_h = (full_h * t).max(0.0);
    let pad_v = 15.0 * t;
    let shell_alpha = (t / 0.22).clamp(0.0, 1.0);
    let content_alpha = ((t - 0.14) / 0.86).clamp(0.0, 1.0);

    let inner: Element<'_, Message> = if content_alpha > 0.01 {
        let step_card = |num: &'static str, title: &'static str, body: &'static str| {
            column![
                text(format!("{num}  {title}"))
                    .size(13)
                    .font(FONT_SEMIBOLD)
                    .color(with_alpha(INK, content_alpha)),
                text(body)
                    .size(12.5)
                    .font(FONT_REGULAR)
                    .color(with_alpha(INK_SECONDARY, content_alpha)),
            ]
            .spacing(4)
            .width(Length::Fill)
        };

        let open_guide_hover = app.motion.hover(ControlId::OpenFullGuide);
        let full_guide_btn = mouse_area(
            button(
                text("Open Guide, FAQ & CLI Commands")
                    .size(12)
                    .font(FONT_SEMIBOLD),
            )
            .padding([6, 12])
            .style(secondary_pill_alpha(open_guide_hover, true, content_alpha))
            .on_press(Message::ToggleFullGuideView(true)),
        )
        .on_enter(Message::HoverControl(ControlId::OpenFullGuide, true))
        .on_exit(Message::HoverControl(ControlId::OpenFullGuide, false))
        .interaction(Interaction::Pointer);

        let hide_hover = app.motion.hover(ControlId::HideGuideBanner);
        let hide_btn = mouse_area(
            button(
                text("Minimize")
                    .size(12)
                    .font(FONT_MEDIUM)
                    .color(with_alpha(
                        lerp_color(INK_SECONDARY, INK, hide_hover),
                        content_alpha,
                    )),
            )
            .padding([6, 11])
            .style(secondary_pill_alpha(hide_hover, false, content_alpha))
            .on_press(Message::ToggleGuide),
        )
        .on_enter(Message::HoverControl(ControlId::HideGuideBanner, true))
        .on_exit(Message::HoverControl(ControlId::HideGuideBanner, false))
        .interaction(Interaction::Pointer);

        row![
            container(Space::new().width(3).height(Length::Fill))
                .style(guide_accent_strip_alpha(content_alpha)),
            column![
                row![
                    column![
                        text("New here? Unpack giant archives without needing double the drive space.")
                            .size(15.5)
                            .font(FONT_SEMIBOLD)
                            .color(with_alpha(INK, content_alpha)),
                        text("StreamZip clears finished parts or sectors right as extraction goes, instead of making you keep both archives and extracted folders at once.")
                            .size(13)
                            .font(FONT_REGULAR)
                            .color(with_alpha(INK_SECONDARY, content_alpha)),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    row![full_guide_btn, hide_btn]
                        .spacing(8)
                        .align_y(Vertical::Center),
                ]
                .spacing(12)
                .align_y(Vertical::Top),
                row![
                    step_card(
                        "1.",
                        "Add files or links",
                        "Drop a .rar, .zip, .7z, or .txt link file anywhere on the window — or grab links copied in your browser.",
                    ),
                    step_card(
                        "2.",
                        "Choose destination",
                        "Pick a save folder below, or leave it blank to neatly unpack next to your download.",
                    ),
                    step_card(
                        "3.",
                        "Learn any feature",
                        "Every switch explains itself simply, or click Open Guide, FAQ & CLI Commands for full plain-English help.",
                    ),
                ]
                .spacing(20)
                .width(Length::Fill),
            ]
            .spacing(12)
            .width(Length::Fill),
        ]
        .spacing(14)
        .height(Length::Fill)
        .into()
    } else {
        Space::new().height(0).into()
    };

    container(inner)
        .width(Length::Fill)
        .height(Length::Fixed(cur_h))
        .padding(Padding {
            top: pad_v,
            right: 18.0,
            bottom: pad_v,
            left: 18.0,
        })
        .clip(true)
        .style(subtle_surface_alpha(shell_alpha))
        .into()
}

// --- Preferences Drawer (Clean, No Dead Knobs, Pop-Free Collapse) ---

fn render_preferences_drawer(app: &StreamZipGui, t: f32) -> Element<'_, Message> {
    let full_h = 152.0;
    let cur_h = (full_h * t).max(0.0);
    let pad_v = 16.0 * t;
    let shell_alpha = (t / 0.22).clamp(0.0, 1.0);
    let content_alpha = ((t - 0.14) / 0.86).clamp(0.0, 1.0);

    let inner: Element<'_, Message> = if content_alpha > 0.01 {
        let is_gui = app.config.default_launch_mode == LaunchMode::Gui;
        let is_tui = app.config.default_launch_mode == LaunchMode::Tui;
        let gui_hover = app.motion.hover(ControlId::PrefModeGui);
        let tui_hover = app.motion.hover(ControlId::PrefModeTui);

        let gui_btn = mouse_area(
            button(text("Desktop Window").size(12.5).font(FONT_MEDIUM))
                .padding([6, 12])
                .style(secondary_pill_alpha(gui_hover, is_gui, content_alpha))
                .on_press(Message::SetDefaultLaunchMode(LaunchMode::Gui)),
        )
        .on_enter(Message::HoverControl(ControlId::PrefModeGui, true))
        .on_exit(Message::HoverControl(ControlId::PrefModeGui, false))
        .interaction(Interaction::Pointer);

        let tui_btn = mouse_area(
            button(text("Terminal UI").size(12.5).font(FONT_MEDIUM))
                .padding([6, 12])
                .style(secondary_pill_alpha(tui_hover, is_tui, content_alpha))
                .on_press(Message::SetDefaultLaunchMode(LaunchMode::Tui)),
        )
        .on_enter(Message::HoverControl(ControlId::PrefModeTui, true))
        .on_exit(Message::HoverControl(ControlId::PrefModeTui, false))
        .interaction(Interaction::Pointer);

        let no_log_pill = canvas(AnimatedPillCanvas {
            progress: app.motion.toggle_no_log.value,
            velocity: app.motion.toggle_no_log.velocity,
            hover_t: app.motion.hover(ControlId::ToggleNoLog),
            alpha: content_alpha,
        })
        .width(Length::Fixed(48.0))
        .height(Length::Fixed(28.0));

        let no_log_control = mouse_area(
            row![
                column![
                    text("Skip per-file log for max speed")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(with_alpha(INK_SECONDARY, content_alpha)),
                    text(if app.no_log {
                        "On (--no-log active)"
                    } else {
                        "Off (show recent file list)"
                    })
                    .size(11.5)
                    .font(FONT_REGULAR)
                    .color(with_alpha(INK_MUTED, content_alpha)),
                ]
                .spacing(2),
                no_log_pill,
            ]
            .spacing(10)
            .align_y(Vertical::Center),
        )
        .on_press(Message::ToggleNoLog(!app.no_log))
        .on_enter(Message::HoverControl(ControlId::ToggleNoLog, true))
        .on_exit(Message::HoverControl(ControlId::ToggleNoLog, false))
        .interaction(Interaction::Pointer);

        let save_hover = app.motion.hover(ControlId::SaveDefaultDir);
        let save_dir_btn = mouse_area(
            button(text("Remember Current Folder").size(12.5).font(FONT_MEDIUM))
                .padding([6, 12])
                .style(secondary_pill_alpha(save_hover, false, content_alpha))
                .on_press(Message::SaveConfigDefaultDir),
        )
        .on_enter(Message::HoverControl(ControlId::SaveDefaultDir, true))
        .on_exit(Message::HoverControl(ControlId::SaveDefaultDir, false))
        .interaction(Interaction::Pointer);

        let mut dest_row = row![save_dir_btn].spacing(6).align_y(Vertical::Center);
        if app.config.default_output_dir.is_some() {
            let clear_hover = app.motion.hover(ControlId::ClearDefaultDir);
            dest_row = dest_row.push(
                mouse_area(
                    button(text("Clear").size(12.5).font(FONT_MEDIUM))
                        .padding([6, 11])
                        .style(secondary_pill_alpha(clear_hover, false, content_alpha))
                        .on_press(Message::ClearDefaultDir),
                )
                .on_enter(Message::HoverControl(ControlId::ClearDefaultDir, true))
                .on_exit(Message::HoverControl(ControlId::ClearDefaultDir, false))
                .interaction(Interaction::Pointer),
            );
        }

        let hint = app
            .status_notice
            .as_deref()
            .unwrap_or("Preferences save automatically whenever changed and apply across GUI, Terminal UI, and CLI.");

        column![
            row![
                column![
                    text("Default view when opening")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(with_alpha(INK_SECONDARY, content_alpha)),
                    row![gui_btn, tui_btn].spacing(8),
                ]
                .spacing(6),
                space::horizontal(),
                column![
                    text("Simultaneous downloads (1-16)")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(with_alpha(INK_SECONDARY, content_alpha)),
                    text_input("4", &app.concurrency_input)
                        .on_input(Message::ConcurrencyChanged)
                        .padding([6, 10])
                        .width(Length::Fixed(105.0))
                        .size(13)
                        .font(FONT_REGULAR)
                        .style(light_input_alpha(content_alpha)),
                ]
                .spacing(6),
                no_log_control,
                column![
                    text("Default destination")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(with_alpha(INK_SECONDARY, content_alpha)),
                    dest_row,
                ]
                .spacing(6),
            ]
            .spacing(16)
            .align_y(Vertical::Bottom),
            text(hint)
                .size(12)
                .font(FONT_REGULAR)
                .color(with_alpha(INK_MUTED, content_alpha)),
        ]
        .spacing(14)
        .into()
    } else {
        Space::new().height(0).into()
    };

    container(inner)
        .width(Length::Fill)
        .height(Length::Fixed(cur_h))
        .padding(Padding {
            top: pad_v,
            right: 18.0,
            bottom: pad_v,
            left: 18.0,
        })
        .clip(true)
        .style(card_surface_alpha(shell_alpha))
        .into()
}

// --- Left Setup Column ---

fn render_setup_column(app: &StreamZipGui) -> Element<'_, Message> {
    let section_title = column![
        text("Set up your unpack")
            .size(17)
            .font(FONT_SEMIBOLD)
            .color(INK),
        text("Pick a file or links on your computer, then choose where they should unpack.")
            .size(13)
            .font(FONT_REGULAR)
            .color(INK_SECONDARY),
    ]
    .spacing(3);

    let tab_bar = render_tab_bar(app);

    let tab_body: Element<'_, Message> = match app.active_tab {
        InputTab::DropArchive => render_drop_tab(app),
        InputTab::Clipboard => render_clipboard_tab(app),
        InputTab::UrlsOrPattern => render_urls_tab(app),
    };

    let dest_section = render_destination_inputs(app);

    let divider = container(Space::new().height(1).width(Length::Fill)).style(hairline_divider);

    let options_section = render_animated_options(app);

    container(
        column![
            section_title,
            tab_bar,
            tab_body,
            dest_section,
            divider,
            options_section,
        ]
        .spacing(16)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([20, 22])
    .style(card_surface)
    .into()
}

struct TabSliderCanvas {
    slider_pos: f32,
}

impl canvas::Program<Message> for TabSliderCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if w <= 12.0 || h <= 6.0 {
            return vec![];
        }

        let inset = 3.0;
        let slot_w = (w - inset * 2.0) / 3.0;
        let pill_x = inset + self.slider_pos.clamp(0.0, 2.0) * slot_w;
        let pill = canvas::Path::rounded_rectangle(
            Point::new(pill_x, inset),
            Size::new(slot_w, h - inset * 2.0),
            border::radius(7.0),
        );

        frame.fill(&pill, SURFACE);
        frame.stroke(
            &pill,
            canvas::Stroke::default()
                .with_color(BORDER)
                .with_width(1.0),
        );

        vec![frame.into_geometry()]
    }
}

fn render_tab_bar(app: &StreamZipGui) -> Element<'_, Message> {
    let slider = canvas(TabSliderCanvas {
        slider_pos: app.motion.tab_slider.value,
    })
    .width(Length::Fill)
    .height(Length::Fixed(36.0));

    let make_tab = |tab: InputTab, id: ControlId, label: &'static str| {
        let selected = app.active_tab == tab;
        let hover = app.motion.hover(id);
        let btn = button(
            container(
                text(label)
                    .size(13)
                    .font(if selected { FONT_SEMIBOLD } else { FONT_MEDIUM }),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(transparent_tab_button(selected, hover));

        let interactive_btn = if app.job_active {
            btn
        } else {
            btn.on_press(Message::SelectTab(tab))
        };

        mouse_area(interactive_btn)
            .on_enter(Message::HoverControl(id, true))
            .on_exit(Message::HoverControl(id, false))
            .interaction(Interaction::Pointer)
    };

    let tab_buttons = row![
        make_tab(InputTab::DropArchive, ControlId::TabDrop, "From Computer"),
        make_tab(InputTab::Clipboard, ControlId::TabClipboard, "Clipboard Links"),
        make_tab(InputTab::UrlsOrPattern, ControlId::TabUrls, "Links or Pattern"),
    ]
    .width(Length::Fill)
    .height(Length::Fixed(36.0))
    .padding([0, 3]);

    container(stack![slider, tab_buttons])
        .width(Length::Fill)
        .height(Length::Fixed(36.0))
        .style(tab_well)
        .into()
}

fn render_drop_tab(app: &StreamZipGui) -> Element<'_, Message> {
    let hover_t = app
        .motion
        .dropzone_hover
        .value
        .max(app.motion.hover(ControlId::Dropzone));
    let has_sel = app.selected_archive.is_some();

    let pick_archive_hover = app.motion.hover(ControlId::PickArchive);
    let pick_urls_hover = app.motion.hover(ControlId::PickUrlFile);

    let mut pick_archive_btn = button(text("Choose Archive...").size(12.5).font(FONT_MEDIUM))
        .padding([8, 14])
        .style(secondary_pill(pick_archive_hover, false));
    let mut pick_urls_btn = button(text("Choose Link List (.txt)").size(12.5).font(FONT_MEDIUM))
        .padding([8, 14])
        .style(secondary_pill(pick_urls_hover, false));

    if !app.job_active {
        pick_archive_btn = pick_archive_btn.on_press(Message::PickArchiveFile);
        pick_urls_btn = pick_urls_btn.on_press(Message::PickUrlsFile);
    }

    let body: Element<'_, Message> = if let Some(path) = &app.selected_archive {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Selected file")
            .to_string();
        let parent_clean = path
            .parent()
            .map(pipeline::clean_path_display)
            .unwrap_or_default();

        let kind_note = if download::looks_like_url_list_file(path) {
            "Link list ready — StreamZip will download every part and unpack automatically."
        } else {
            let low = file_name.to_ascii_lowercase();
            if low.ends_with(".rar") {
                "RAR archive selected — multi-part volumes will be removed one by one as unpacking proceeds."
            } else if low.ends_with(".7z") || low.contains(".7z.") {
                "7-Zip archive ready — all parts will unpack directly into your output folder."
            } else if low.ends_with(".tar.gz") || low.ends_with(".tgz") {
                "Compressed archive ready to unpack directly."
            } else {
                "Archive selected and ready to unpack cleanly."
            }
        };

        let mut btn_row = row![
            interactive(pick_archive_btn, ControlId::PickArchive),
            interactive(pick_urls_btn, ControlId::PickUrlFile),
        ]
        .spacing(8);

        if !app.job_active {
            let clear_hover = app.motion.hover(ControlId::ClearArchive);
            btn_row = btn_row.push(
                mouse_area(
                    button(text("Clear").size(12.5).font(FONT_MEDIUM))
                        .padding([8, 12])
                        .style(topbar_link(clear_hover, false))
                        .on_press(Message::ClearArchive),
                )
                .on_enter(Message::HoverControl(ControlId::ClearArchive, true))
                .on_exit(Message::HoverControl(ControlId::ClearArchive, false))
                .interaction(Interaction::Pointer),
            );
        }

        column![
            text(file_name)
                .size(15)
                .font(FONT_SEMIBOLD)
                .color(INK),
            text(parent_clean)
                .size(12.5)
                .font(FONT_REGULAR)
                .color(INK_MUTED),
            text(kind_note)
                .size(12.5)
                .font(FONT_REGULAR)
                .color(COBALT),
            btn_row,
        ]
        .spacing(6)
        .width(Length::Fill)
        .into()
    } else {
        let headline = if app.file_drag_over {
            "Release your file to load it into StreamZip"
        } else {
            "Drag any archive or link list (.txt) anywhere onto this window"
        };

        column![
            text(headline)
                .size(14.5)
                .font(FONT_MEDIUM)
                .color(if app.file_drag_over { COBALT } else { INK }),
            text("Works with .rar, .zip, .7z, .tar.gz, multi-part releases (.part01.rar), and .txt link lists.")
                .size(12.5)
                .font(FONT_REGULAR)
                .color(INK_SECONDARY),
            row![
                interactive(pick_archive_btn, ControlId::PickArchive),
                interactive(pick_urls_btn, ControlId::PickUrlFile),
            ]
            .spacing(8),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    };

    mouse_area(
        container(body)
            .width(Length::Fill)
            .padding([16, 18])
            .style(dropzone_surface(hover_t, app.file_drag_over, has_sel)),
    )
    .on_enter(Message::HoverControl(ControlId::Dropzone, true))
    .on_exit(Message::HoverControl(ControlId::Dropzone, false))
    .into()
}

fn render_clipboard_tab(app: &StreamZipGui) -> Element<'_, Message> {
    let refresh_hover = app.motion.hover(ControlId::ReadClipboard);
    let mut refresh_btn = button(text("Check Clipboard Again").size(12.5).font(FONT_MEDIUM))
        .padding([7, 13])
        .style(secondary_pill(refresh_hover, false));
    if !app.job_active {
        refresh_btn = refresh_btn.on_press(Message::RefreshClipboard);
    }

    let count = app.clipboard_urls.len();
    let header_desc = if count > 0 {
        format!(
            "Found {} download link{} ready on your clipboard.",
            count,
            if count == 1 { "" } else { "s" }
        )
    } else {
        "No download links detected on your clipboard yet.".to_string()
    };

    let body: Element<'_, Message> = if let Some(err) = &app.clipboard_error {
        text(format!("Could not read clipboard: {err}"))
            .size(12.5)
            .font(FONT_REGULAR)
            .color(CRIMSON)
            .into()
    } else if app.clipboard_urls.is_empty() {
        text("Copy direct links from your web browser, Real-Debrid, or download host, then click Check Clipboard Again.")
            .size(12.5)
            .font(FONT_REGULAR)
            .color(INK_SECONDARY)
            .into()
    } else {
        let mut list = column![].spacing(5);
        for (i, u) in app.clipboard_urls.iter().take(5).enumerate() {
            let fname = download::derive_filename_from_url(u)
                .unwrap_or_else(|_| format!("Part {}", i + 1));
            list = list.push(
                row![
                    text(format!("{}.", i + 1))
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(INK_MUTED),
                    text(fname)
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(INK),
                    text(truncate_middle(u, 48))
                        .size(12)
                        .font(FONT_REGULAR)
                        .color(INK_MUTED),
                ]
                .spacing(8)
                .align_y(Vertical::Center),
            );
        }
        if count > 5 {
            list = list.push(
                text(format!("Plus {} more file parts queued.", count - 5))
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .color(COBALT),
            );
        }
        list.into()
    };

    container(
        column![
            row![
                text(header_desc)
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .color(if count > 0 { COBALT } else { INK_SECONDARY }),
                space::horizontal(),
                interactive(refresh_btn, ControlId::ReadClipboard),
            ]
            .spacing(10)
            .align_y(Vertical::Center),
            body,
        ]
        .spacing(10),
    )
    .width(Length::Fill)
    .padding([16, 18])
    .style(subtle_surface)
    .into()
}

fn render_urls_tab(app: &StreamZipGui) -> Element<'_, Message> {
    let pick_hover = app.motion.hover(ControlId::PickUrlFile);
    let example_hover = app.motion.hover(ControlId::PastePatternExample);

    let mut pick_btn = button(text("Attach .txt File").size(12.5).font(FONT_MEDIUM))
        .padding([6, 12])
        .style(secondary_pill(pick_hover, app.selected_urls_file.is_some()));
    let mut example_btn = button(text("Try Pattern Example").size(12.5).font(FONT_MEDIUM))
        .padding([6, 12])
        .style(topbar_link(example_hover, false));

    if !app.job_active {
        pick_btn = pick_btn.on_press(Message::PickUrlsFile);
        example_btn = example_btn.on_press(Message::UsePatternExample);
    }

    let mut header_row = row![
        text("Paste links (one per line) or a numbered range")
            .size(13)
            .font(FONT_MEDIUM)
            .color(INK_SECONDARY),
        space::horizontal(),
        interactive(example_btn, ControlId::PastePatternExample),
        interactive(pick_btn, ControlId::PickUrlFile),
    ]
    .spacing(8)
    .align_y(Vertical::Center);

    if let Some(file) = &app.selected_urls_file {
        let name = file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("links.txt");
        let clear_url_hover = app.motion.hover(ControlId::ClearUrlsFile);
        let attached = button(
            text(format!("Attached: {name}  (remove)"))
                .size(12)
                .font(FONT_MEDIUM),
        )
        .padding([5, 10])
        .style(secondary_pill(clear_url_hover, true));
        let attached_btn = if !app.job_active {
            Element::from(
                mouse_area(attached.on_press(Message::ClearUrlsFile))
                    .on_enter(Message::HoverControl(ControlId::ClearUrlsFile, true))
                    .on_exit(Message::HoverControl(ControlId::ClearUrlsFile, false))
                    .interaction(Interaction::Pointer),
            )
        } else {
            attached.into()
        };
        header_row = header_row.push(attached_btn);
    }

    let mut editor = text_editor(&app.urls_editor)
        .placeholder("Paste direct URLs one per line, or use {01..20} like:\nhttps://example.com/Download.part{01..20}.rar")
        .height(Length::Fixed(92.0))
        .padding(11)
        .size(13)
        .font(FONT_REGULAR)
        .style(light_editor);

    if !app.job_active {
        editor = editor.on_action(Message::EditUrlsContent);
    }

    let editor_wrapped = mouse_area(editor)
        .on_enter(Message::HoverControl(ControlId::UrlsEditor, true))
        .on_exit(Message::HoverControl(ControlId::UrlsEditor, false));

    column![header_row, editor_wrapped]
        .spacing(8)
        .width(Length::Fill)
        .into()
}

fn render_destination_inputs(app: &StreamZipGui) -> Element<'_, Message> {
    let browse_hover = app.motion.hover(ControlId::BrowseOutput);

    let mut out_input = text_input(
        "Automatic — unpacks neatly into a folder right next to your archive",
        &app.output_dir_text,
    )
    .padding([9, 12])
    .size(13)
    .font(FONT_REGULAR)
    .style(light_input);

    let mut pass_input = text_input("Optional password", &app.password_text)
        .secure(true)
        .padding([9, 12])
        .width(Length::Fixed(180.0))
        .size(13)
        .font(FONT_REGULAR)
        .style(light_input);

    let mut browse_btn = button(text("Browse...").size(12.5).font(FONT_MEDIUM))
        .padding([9, 14])
        .style(secondary_pill(browse_hover, false));

    if !app.job_active {
        out_input = out_input.on_input(Message::OutputDirChanged);
        pass_input = pass_input.on_input(Message::PasswordChanged);
        browse_btn = browse_btn.on_press(Message::BrowseOutputDir);
    }

    row![
        column![
            text("Where should files go?")
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(INK_SECONDARY),
            row![out_input, interactive(browse_btn, ControlId::BrowseOutput)]
                .spacing(8)
                .align_y(Vertical::Center),
        ]
        .spacing(5)
        .width(Length::Fill),
        column![
            text("Password (if locked)")
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(INK_SECONDARY),
            pass_input,
        ]
        .spacing(5),
    ]
    .spacing(12)
    .align_y(Vertical::Bottom)
    .into()
}

// --- Custom Smooth Spring Animated Pill Switches ---

struct AnimatedPillCanvas {
    progress: f32,
    velocity: f32,
    hover_t: f32,
    alpha: f32,
}

impl canvas::Program<Message> for AnimatedPillCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let a = self.alpha.clamp(0.0, 1.0);
        if a <= 0.01 {
            return vec![];
        }

        let w = bounds.width;
        let h = bounds.height;
        let t = self.progress.clamp(0.0, 1.0);
        let hover = self.hover_t.clamp(0.0, 1.0);

        if hover > 0.02 {
            let halo_col = lerp_color(
                with_alpha(INK_MUTED, 0.08 * hover * a),
                with_alpha(COBALT, 0.14 * hover * a),
                t,
            );
            let halo = canvas::Path::rounded_rectangle(
                Point::new(0.0, 0.0),
                Size::new(w, h),
                border::radius(h * 0.5),
            );
            frame.fill(&halo, halo_col);
        }

        let inset_x = 3.0;
        let inset_y = 3.0;
        let track_w = (w - inset_x * 2.0).max(16.0);
        let track_h = (h - inset_y * 2.0).max(12.0);
        let r = track_h * 0.5;

        let off_track = lerp_color(
            Color::from_rgb(0.83, 0.825, 0.79),
            Color::from_rgb(0.76, 0.755, 0.72),
            hover,
        );
        let on_track = lerp_color(COBALT, Color::from_rgb(0.09, 0.25, 0.72), hover * 0.5);
        let track_col = with_alpha(lerp_color(off_track, on_track, t), a);

        let track = canvas::Path::rounded_rectangle(
            Point::new(inset_x, inset_y),
            Size::new(track_w, track_h),
            border::radius(r),
        );
        frame.fill(&track, track_col);

        let knob_pad = 2.5;
        let knob_h = (track_h - knob_pad * 2.0).max(8.0);
        let speed_stretch = (self.velocity.abs() * 0.45).clamp(0.0, 4.0);
        let knob_w = knob_h + speed_stretch;
        let min_x = inset_x + knob_pad;
        let max_x = inset_x + track_w - knob_pad - knob_w;
        let knob_x = min_x + (max_x - min_x) * t;
        let knob_y = inset_y + knob_pad;

        let knob_shadow = canvas::Path::rounded_rectangle(
            Point::new(knob_x, knob_y + 1.0),
            Size::new(knob_w, knob_h),
            border::radius(knob_h * 0.5),
        );
        frame.fill(&knob_shadow, Color::from_rgba(0.0, 0.0, 0.0, 0.14 * a));

        let knob = canvas::Path::rounded_rectangle(
            Point::new(knob_x, knob_y),
            Size::new(knob_w, knob_h),
            border::radius(knob_h * 0.5),
        );
        frame.fill(&knob, with_alpha(WHITE, a));

        vec![frame.into_geometry()]
    }
}

fn render_animated_options(app: &StreamZipGui) -> Element<'_, Message> {
    let option_row = |title: &'static str,
                      subtitle: &'static str,
                      progress: f32,
                      velocity: f32,
                      ctrl: ControlId,
                      on_toggle: Message| {
        let hover_t = app.motion.hover(ctrl);
        let pill = canvas(AnimatedPillCanvas {
            progress,
            velocity,
            hover_t,
            alpha: 1.0,
        })
        .width(Length::Fixed(48.0))
        .height(Length::Fixed(28.0));

        let inner = container(
            row![
                column![
                    text(title).size(13.5).font(FONT_MEDIUM).color(INK),
                    text(subtitle)
                        .size(12.5)
                        .font(FONT_REGULAR)
                        .color(INK_MUTED),
                ]
                .spacing(2)
                .width(Length::Fill),
                pill,
            ]
            .spacing(14)
            .align_y(Vertical::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([8, 10])
        .style(move |_theme| container::Style {
            background: Some(iced::Background::Color(with_alpha(
                SURFACE_TINTED,
                hover_t * 0.42,
            ))),
            border: iced::Border {
                color: with_alpha(BORDER, hover_t),
                width: 1.0,
                radius: border::radius(9.0),
            },
            ..Default::default()
        });

        let mut area = mouse_area(inner)
            .on_enter(Message::HoverControl(ctrl, true))
            .on_exit(Message::HoverControl(ctrl, false));
        if !app.job_active {
            area = area
                .on_press(on_toggle)
                .interaction(Interaction::Pointer);
        }
        Element::from(area)
    };

    column![
        option_row(
            "Check files for errors before unpacking",
            "Makes sure no download parts are damaged before anything is removed.",
            app.motion.toggle_verify.value,
            app.motion.toggle_verify.velocity,
            ControlId::ToggleVerify,
            Message::ToggleVerifyFirst(!app.verify_first),
        ),
        option_row(
            "Keep the original archive files afterward",
            "Turns off auto-cleanup so your downloaded .rar or .zip files stay on your drive.",
            app.motion.toggle_keep.value,
            app.motion.toggle_keep.velocity,
            ControlId::ToggleKeep,
            Message::ToggleKeepSource(!app.keep_source),
        ),
        option_row(
            "Save progress checkpoint file",
            "Leaves a tiny recovery note next to the archive after finishing.",
            app.motion.toggle_journal.value,
            app.motion.toggle_journal.velocity,
            ControlId::ToggleJournal,
            Message::ToggleKeepJournal(!app.keep_journal),
        ),
    ]
    .spacing(4)
    .width(Length::Fill)
    .into()
}

// --- Right Progress & Space Freed Column ---

struct ProgressSplineCanvas {
    progress_fill: f32,
    reclaim_fill: f32,
    shimmer_phase: f32,
    active_blend: f32,
    completion_flash: f32,
    sparkline: SparklineHistory,
}

impl canvas::Program<Message> for ProgressSplineCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if w <= 24.0 || h <= 40.0 {
            return vec![];
        }

        let bar_col = if self.completion_flash > 0.05 {
            lerp_color(COBALT, SAGE, self.completion_flash)
        } else {
            COBALT
        };

        let track_h = 11.0;
        let track = canvas::Path::rounded_rectangle(
            Point::new(0.0, 2.0),
            Size::new(w, track_h),
            border::radius(track_h * 0.5),
        );
        frame.fill(&track, SURFACE_TINTED);

        let clamped = self.progress_fill.clamp(0.0, 1.0);
        if clamped > 0.002 {
            let fill_w = (w * clamped).max(track_h.min(w));
            let fill_path = canvas::Path::rounded_rectangle(
                Point::new(0.0, 2.0),
                Size::new(fill_w, track_h),
                border::radius(track_h * 0.5),
            );
            frame.fill(&fill_path, bar_col);

            if self.active_blend > 0.05 && fill_w > 32.0 {
                let band_w = (fill_w * 0.25).clamp(20.0, 64.0);
                let band_x = (fill_w - band_w).max(0.0) * self.shimmer_phase;
                let shimmer = canvas::Path::rounded_rectangle(
                    Point::new(band_x, 3.5),
                    Size::new(band_w, track_h - 3.0),
                    border::radius(4.0),
                );
                frame.fill(&shimmer, with_alpha(WHITE, 0.36 * self.active_blend));
            }
        }

        let rec_y = 20.0;
        let rec_h = 5.0;
        let rec_track = canvas::Path::rounded_rectangle(
            Point::new(0.0, rec_y),
            Size::new(w, rec_h),
            border::radius(2.5),
        );
        frame.fill(&rec_track, SURFACE_TINTED);

        let rec = self.reclaim_fill.clamp(0.0, 1.0);
        if rec > 0.002 {
            let rw = (w * rec).max(5.0);
            let rec_bar = canvas::Path::rounded_rectangle(
                Point::new(0.0, rec_y),
                Size::new(rw, rec_h),
                border::radius(2.5),
            );
            frame.fill(&rec_bar, SAGE);
        }

        let sy = 36.0;
        let sh = (h - sy).max(40.0);
        let box_path = canvas::Path::rounded_rectangle(
            Point::new(0.0, sy),
            Size::new(w, sh),
            border::radius(9.0),
        );
        frame.fill(&box_path, SURFACE_SUBTLE);
        frame.stroke(
            &box_path,
            canvas::Stroke::default()
                .with_color(BORDER)
                .with_width(1.0),
        );

        let mid_y = sy + sh * 0.5;
        let guide = canvas::Path::line(Point::new(10.0, mid_y), Point::new(w - 10.0, mid_y));
        frame.stroke(
            &guide,
            canvas::Stroke::default()
                .with_color(with_alpha(BORDER_STRONG, 0.35))
                .with_width(1.0),
        );

        let count = self.sparkline.len();
        if count >= 2 {
            let x0 = 10.0;
            let x1 = w - 10.0;
            let y0 = sy + 9.0;
            let y1 = sy + sh - 9.0;
            let span_x = (x1 - x0).max(1.0);
            let span_y = (y1 - y0).max(1.0);
            let peak = self.sparkline.peak_mbps().max(1.0);
            let cap_denom = (self.sparkline.capacity().saturating_sub(1)).max(1) as f32;
            let start_slot = self.sparkline.capacity().saturating_sub(count);

            let mut points = Vec::with_capacity(count);
            for (idx, val) in self.sparkline.iter().enumerate() {
                let slot = (start_slot + idx) as f32;
                let px = x0 + (slot / cap_denom) * span_x;
                let norm = (val / peak).clamp(0.0, 1.0);
                let py = y1 - norm * span_y;
                points.push(Point::new(px, py));
            }

            if let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) {
                let area = canvas::Path::new(|b| {
                    b.move_to(Point::new(first.x, y1));
                    for &pt in &points {
                        b.line_to(pt);
                    }
                    b.line_to(Point::new(last.x, y1));
                    b.close();
                });
                frame.fill(&area, with_alpha(bar_col, 0.11));

                let curve = canvas::Path::new(|b| {
                    b.move_to(first);
                    for &pt in points.iter().skip(1) {
                        b.line_to(pt);
                    }
                });
                frame.stroke(
                    &curve,
                    canvas::Stroke::default()
                        .with_color(bar_col)
                        .with_width(1.8),
                );

                if self.active_blend > 0.05 {
                    let halo = canvas::Path::circle(last, 5.0);
                    frame.fill(&halo, with_alpha(bar_col, 0.24 * self.active_blend));
                }
                let head = canvas::Path::circle(last, 2.7);
                frame.fill(&head, bar_col);
            }
        }

        vec![frame.into_geometry()]
    }
}

fn render_progress_column(app: &StreamZipGui) -> Element<'_, Message> {
    let snap: &LiveSnapshot = &app.snapshot;
    let is_dl = matches!(snap.phase, AppPhase::Downloading);

    let pct_val = app.motion.count_pct.value.clamp(0.0, 100.0);
    let accent = if matches!(app.job_status, JobStatusSnapshot::Completed { .. }) && !app.job_active
    {
        SAGE
    } else if matches!(app.job_status, JobStatusSnapshot::Failed(_)) && !app.job_active {
        CRIMSON
    } else {
        COBALT
    };

    let (status_heading, status_detail): (String, String) = if app.job_active {
        let h = if is_dl {
            format!(
                "Downloading part {} of {}",
                snap.dl_done_parts.min(snap.dl_total_parts).max(1),
                snap.dl_total_parts.max(1)
            )
        } else if snap.status_line.starts_with("Verif") {
            "Checking files for errors...".to_string()
        } else {
            format!("Unpacking {}", snap.archive_name)
        };
        let d = if snap.status_line.is_empty() {
            "Working smoothly in the background...".to_string()
        } else {
            snap.status_line.clone()
        };
        (h, d)
    } else {
        match &app.job_status {
            JobStatusSnapshot::Completed {
                files_count,
                reclaimed_bytes,
                kept_download_dir,
                ..
            } => {
                let d = if let Some(dl) = kept_download_dir {
                    format!(
                        "{} unpacked. Original downloads kept at {}.",
                        format_int_commas(*files_count),
                        pipeline::clean_path_display(dl)
                    )
                } else {
                    format!(
                        "{} files ready and {} freed during unpack.",
                        format_int_commas(*files_count),
                        format_mb_human(*reclaimed_bytes as f32 / 1_048_576.0)
                    )
                };
                ("Everything finished cleanly".to_string(), d)
            }
            JobStatusSnapshot::Failed(err) => (
                "Something interrupted the unpack".to_string(),
                err.clone(),
            ),
            JobStatusSnapshot::Cancelled => (
                "Stopped safely".to_string(),
                "Your partial progress was preserved where supported.".to_string(),
            ),
            _ => (
                "Ready when you are".to_string(),
                "Add a file or paste links on the left, then click Start.".to_string(),
            ),
        }
    };

    let hero_header = row![
        column![
            text(status_heading)
                .size(16)
                .font(FONT_SEMIBOLD)
                .color(INK),
            text(status_detail)
                .size(12.5)
                .font(FONT_REGULAR)
                .color(
                    if matches!(app.job_status, JobStatusSnapshot::Failed(_)) && !app.job_active {
                        CRIMSON
                    } else {
                        INK_SECONDARY
                    }
                ),
        ]
        .spacing(4)
        .width(Length::Fill),
        text(format!("{pct_val:.1}%"))
            .size(30)
            .font(FONT_BOLD)
            .color(accent),
    ]
    .spacing(12)
    .align_y(Vertical::Center);

    let spline_canvas = canvas(ProgressSplineCanvas {
        progress_fill: app.motion.progress_fill.value,
        reclaim_fill: app.motion.reclaim_fill.value,
        shimmer_phase: app.motion.shimmer_phase,
        active_blend: app.motion.job_active_blend.value,
        completion_flash: app.motion.completion_flash.value,
        sparkline: app.motion.sparkline.clone(),
    })
    .width(Length::Fill)
    .height(Length::Fixed(108.0));

    let space_freed_disp = format_mb_human(app.motion.count_reclaimed_mb.value.max(0.0));
    let files_disp = format_int_commas(app.motion.count_files.value.round().max(0.0) as u64);
    let pace_disp = if app.job_active || app.motion.throughput_mbps.value > 0.08 {
        format!(
            "{:.1} MB/s  ·  {}",
            app.motion.throughput_mbps.value.max(0.0),
            snap.eta_label
        )
    } else if app.motion.count_processed_mb.value > 0.1 {
        format!("{} processed", format_mb_human(app.motion.count_processed_mb.value))
    } else {
        "Waiting to start".to_string()
    };

    let stats_row = row![
        column![
            text("Space freed").size(12).font(FONT_REGULAR).color(INK_MUTED),
            text(space_freed_disp)
                .size(16)
                .font(FONT_SEMIBOLD)
                .color(SAGE),
        ]
        .spacing(2)
        .width(Length::Fill),
        column![
            text("Files unpacked")
                .size(12)
                .font(FONT_REGULAR)
                .color(INK_MUTED),
            text(files_disp).size(16).font(FONT_SEMIBOLD).color(INK),
        ]
        .spacing(2)
        .width(Length::Fill),
        column![
            text("Pace").size(12).font(FONT_REGULAR).color(INK_MUTED),
            text(pace_disp)
                .size(14.5)
                .font(FONT_MEDIUM)
                .color(INK_SECONDARY),
        ]
        .spacing(2)
        .width(Length::Fill),
    ]
    .spacing(12)
    .width(Length::Fill);

    let cta_label = match app.active_tab {
        InputTab::DropArchive => {
            if app
                .selected_archive
                .as_ref()
                .is_some_and(|p| download::looks_like_url_list_file(p))
            {
                "Download & Unpack Files"
            } else {
                "Unpack Archive"
            }
        }
        InputTab::Clipboard | InputTab::UrlsOrPattern => "Download & Unpack Files",
    };

    let cta_btn: Element<'_, Message> = if app.job_active {
        let cancel_hover = app.motion.hover(ControlId::CancelAction);
        interactive(
            button(
                container(text("Stop Safely").size(13.5).font(FONT_SEMIBOLD))
                    .width(Length::Fill)
                    .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding([11, 18])
            .style(cta_danger(cancel_hover))
            .on_press(Message::CancelPipeline),
            ControlId::CancelAction,
        )
    } else {
        let start_hover = app.motion.hover(ControlId::PrimaryAction);
        let ready = app.is_ready_to_start();
        let mut b = button(
            container(text(cta_label).size(13.5).font(FONT_SEMIBOLD))
                .width(Length::Fill)
                .center_x(Length::Fill),
        )
        .width(Length::Fill)
        .padding([11, 18])
        .style(cta_primary(start_hover, ready));
        if ready {
            b = b.on_press(Message::StartPipeline);
        }
        interactive(b, ControlId::PrimaryAction)
    };

    let can_open = app.last_output_dir.as_ref().is_some_and(|p| p.exists());
    let mut actions = row![cta_btn].spacing(8).width(Length::Fill);
    if can_open {
        let open_hover = app.motion.hover(ControlId::OpenOutputFolder);
        actions = actions.push(interactive(
            button(text("Open Folder").size(13).font(FONT_MEDIUM))
                .padding([11, 16])
                .style(secondary_pill(open_hover, false))
                .on_press(Message::OpenOutputFolder),
            ControlId::OpenOutputFolder,
        ));
    }

    let mut feed_col = column![].spacing(4).width(Length::Fill);
    if app.no_log && app.job_active {
        feed_col = feed_col.push(
            text("Per-file log hidden for maximum extraction speed (toggle in Preferences).")
                .size(12.5)
                .font(FONT_REGULAR)
                .color(INK_MUTED),
        );
    } else if snap.logs.is_empty() {
        feed_col = feed_col.push(
            text("Important milestones — like verified parts and freed space — appear cleanly here.")
                .size(12.5)
                .font(FONT_REGULAR)
                .color(INK_MUTED),
        );
    } else {
        for entry in snap.logs.iter().rev().take(24) {
            let line_col = if entry.contains("ERROR") || entry.contains("FAILED") {
                CRIMSON
            } else if entry.contains("Deleted") || entry.contains("TRUNCATED") {
                SAGE
            } else {
                INK_SECONDARY
            };
            feed_col = feed_col.push(
                text(entry.clone())
                    .size(12.5)
                    .font(FONT_REGULAR)
                    .color(line_col),
            );
        }
    }

    let logs_inner = smooth_scroll(
        scrollable(feed_col)
            .id(logs_scroll_id())
            .width(Length::Fill)
            .height(Length::Fixed(120.0))
            .style(light_scrollable),
        true,
        Message::WheelLogs,
    );

    let updates_box = mouse_area(
        container(logs_inner)
            .width(Length::Fill)
            .padding([10, 12])
            .style(subtle_surface),
    )
    .on_enter(Message::HoverControl(ControlId::LogsBox, true))
    .on_exit(Message::HoverControl(ControlId::LogsBox, false));

    let complete_card = if matches!(app.job_status, JobStatusSnapshot::Completed { .. }) && !app.job_active
    {
        container(
            text("Done! Finished archive parts were cleared according to your settings.")
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(SAGE),
        )
        .width(Length::Fill)
        .padding([8, 12])
        .style(notice_banner(SAGE, SAGE_SOFT))
    } else {
        container(Space::new().height(0)).height(0)
    };

    container(
        column![
            hero_header,
            spline_canvas,
            stats_row,
            complete_card,
            actions,
            column![
                text("Recent activity")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .color(INK_SECONDARY),
                updates_box,
            ]
            .spacing(6),
        ]
        .spacing(15)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([20, 22])
    .style(card_surface)
    .into()
}

fn format_mb_human(mb: f32) -> String {
    if mb < 0.05 {
        "0 MB".to_string()
    } else if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{:.0} MB", mb)
    } else {
        format!("{:.1} MB", mb)
    }
}

fn format_int_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn truncate_middle(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        return s.to_string();
    }
    let keep = (max_len.saturating_sub(3)) / 2;
    let head: String = s.chars().take(keep).collect();
    let tail_chars: Vec<char> = s.chars().rev().take(keep).collect();
    let tail: String = tail_chars.into_iter().rev().collect();
    format!("{head}...{tail}")
}
