use iced::alignment::Vertical;
use iced::border;
use iced::mouse::{self, Interaction};
use iced::widget::{button, canvas, column, container, mouse_area, row, text, Space};
use iced::{Color, Element, Length, Padding, Point, Rectangle, Renderer, Theme};

use super::motion::ControlId;
use super::theme::{
    card_surface, notice_banner, secondary_pill, secondary_pill_alpha, subtle_surface,
    topbar_link, with_alpha, COBALT, COBALT_SOFT, FONT_MEDIUM, FONT_REGULAR, FONT_SEMIBOLD, INK,
    INK_MUTED, INK_SECONDARY, SAGE, SAGE_SOFT, SURFACE_SUBTLE,
};
use super::{Message, StreamZipGui};

struct AccordionChevronCanvas {
    open_t: f32,
    color: Color,
}

impl canvas::Program<Message> for AccordionChevronCanvas {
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

        let angle = self.open_t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
        let (sin_a, cos_a) = angle.sin_cos();

        let rotate = |px: f32, py: f32| -> Point {
            Point::new(cx + px * cos_a - py * sin_a, cy + px * sin_a + py * cos_a)
        };

        let p0 = rotate(-2.2, -4.2);
        let p1 = rotate(2.4, 0.0);
        let p2 = rotate(-2.2, 4.2);

        let chev = canvas::Path::new(|b| {
            b.move_to(p0);
            b.line_to(p1);
            b.line_to(p2);
        });
        frame.stroke(
            &chev,
            canvas::Stroke::default()
                .with_color(self.color)
                .with_width(1.6),
        );

        vec![frame.into_geometry()]
    }
}

pub fn render_guide_page(app: &StreamZipGui) -> Element<'_, Message> {
    let expand_hover = app.motion.hover(ControlId::ExpandAllFaq);
    let collapse_hover = app.motion.hover(ControlId::CollapseAllFaq);
    let back_hover = app.motion.hover(ControlId::BackToUnpacker);

    let header_bar = row![
        column![
            text("Guide, Features & Command Reference")
                .size(21)
                .font(FONT_SEMIBOLD)
                .color(INK),
            text("Plain-English answers on how StreamZip saves space, handles downloads, and runs from Command Prompt or Terminal.")
                .size(13.5)
                .font(FONT_REGULAR)
                .color(INK_SECONDARY),
        ]
        .spacing(4)
        .width(Length::Fill),
        row![
            mouse_area(
                button(text("Expand All").size(12.5).font(FONT_MEDIUM))
                    .padding([7, 13])
                    .style(topbar_link(expand_hover, false))
                    .on_press(Message::SetAllFaqSections(true)),
            )
            .on_enter(Message::HoverControl(ControlId::ExpandAllFaq, true))
            .on_exit(Message::HoverControl(ControlId::ExpandAllFaq, false))
            .interaction(Interaction::Pointer),
            mouse_area(
                button(text("Collapse All").size(12.5).font(FONT_MEDIUM))
                    .padding([7, 13])
                    .style(topbar_link(collapse_hover, false))
                    .on_press(Message::SetAllFaqSections(false)),
            )
            .on_enter(Message::HoverControl(ControlId::CollapseAllFaq, true))
            .on_exit(Message::HoverControl(ControlId::CollapseAllFaq, false))
            .interaction(Interaction::Pointer),
            mouse_area(
                button(text("Back to Unpacker").size(12.5).font(FONT_SEMIBOLD))
                    .padding([8, 15])
                    .style(secondary_pill(back_hover, true))
                    .on_press(Message::ToggleFullGuideView(false)),
            )
            .on_enter(Message::HoverControl(ControlId::BackToUnpacker, true))
            .on_exit(Message::HoverControl(ControlId::BackToUnpacker, false))
            .interaction(Interaction::Pointer),
        ]
        .spacing(8)
        .align_y(Vertical::Center),
    ]
    .spacing(14)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let mut page_col = column![header_bar].spacing(14).width(Length::Fill);

    if let Some(msg) = &app.copy_notice {
        page_col = page_col.push(
            container(text(msg).size(12.5).font(FONT_MEDIUM).color(SAGE))
                .width(Length::Fill)
                .padding([9, 14])
                .style(notice_banner(SAGE, SAGE_SOFT)),
        );
    }

    let s0 = accordion_section(
        app,
        0,
        ControlId::Faq0,
        "How StreamZip frees hard drive space while unpacking",
        "Why a 100 GB archive does not require 200 GB of free space.",
        265.0,
        render_section_space_saving,
    );

    let s1 = accordion_section(
        app,
        1,
        ControlId::Faq1,
        "Supported archive formats & ways to add files or links",
        "What multi-part .rar, .zip, .7z, clipboard links, and {01..N} patterns do.",
        260.0,
        render_section_sources,
    );

    let s2 = accordion_section(
        app,
        2,
        ControlId::Faq2,
        "What every toggle, folder setting, and preference means",
        "Simple non-technical descriptions of every switch in StreamZip.",
        290.0,
        render_section_options,
    );

    let s3 = accordion_section(
        app,
        3,
        ControlId::Faq3,
        "Internet drops, pausing, sleep protection & safe resume",
        "What happens if Wi-Fi goes out or you click Stop Safely partway through.",
        225.0,
        render_section_resilience,
    );

    let s4 = accordion_section(
        app,
        4,
        ControlId::Faq4,
        "Command Line (CLI) & Terminal Mode reference",
        "Copyable examples and every flag explained without guessing.",
        560.0,
        |alpha| render_section_cli(app, alpha),
    );

    let s5 = accordion_section(
        app,
        5,
        ControlId::Faq5,
        "Common questions & troubleshooting",
        "Quick answers for NTFS vs exFAT drives, vanished .part files, and launch mode.",
        265.0,
        render_section_faq,
    );

    page_col = page_col
        .push(s0)
        .push(s1)
        .push(s2)
        .push(s3)
        .push(s4)
        .push(s5);

    container(page_col)
        .width(Length::Fill)
        .max_width(1240.0)
        .padding(Padding {
            top: 20.0,
            right: 24.0,
            bottom: 32.0,
            left: 24.0,
        })
        .into()
}

fn accordion_section<'a>(
    app: &StreamZipGui,
    index: usize,
    ctrl: ControlId,
    title: &'static str,
    summary: &'static str,
    approx_body_h: f32,
    build_body: impl FnOnce(f32) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let t = app.motion.guide_sections[index].value.clamp(0.0, 1.0);
    let open_target = app.motion.guide_sections[index].target > 0.5;
    let hover = app.motion.hover(ctrl);

    let chevron = canvas(AccordionChevronCanvas {
        open_t: t,
        color: if open_target || hover > 0.2 {
            COBALT
        } else {
            INK_SECONDARY
        },
    })
    .width(Length::Fixed(18.0))
    .height(Length::Fixed(18.0));

    let header_row = container(
        row![
            chevron,
            column![
                text(title).size(15).font(FONT_SEMIBOLD).color(INK),
                text(summary)
                    .size(12.5)
                    .font(FONT_REGULAR)
                    .color(INK_MUTED),
            ]
            .spacing(2)
            .width(Length::Fill),
            text(if open_target { "Collapse" } else { "Expand" })
                .size(12)
                .font(FONT_MEDIUM)
                .color(if open_target || hover > 0.2 {
                    COBALT
                } else {
                    INK_MUTED
                }),
        ]
        .spacing(12)
        .align_y(Vertical::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([14, 18])
    .style(move |_theme| container::Style {
        background: Some(iced::Background::Color(if open_target {
            with_alpha(COBALT_SOFT, 0.35 + 0.25 * hover)
        } else if hover > 0.02 {
            with_alpha(SURFACE_SUBTLE, hover)
        } else {
            Color::TRANSPARENT
        })),
        border: iced::Border {
            radius: border::radius(11.0),
            ..Default::default()
        },
        ..Default::default()
    });

    let clickable_header = mouse_area(header_row)
        .on_press(Message::ToggleFaqSection(index))
        .on_enter(Message::HoverControl(ctrl, true))
        .on_exit(Message::HoverControl(ctrl, false))
        .interaction(Interaction::Pointer);

    let mut card_col = column![clickable_header].spacing(0).width(Length::Fill);

    if t > 0.003 {
        let content_alpha = ((t - 0.14) / 0.86).clamp(0.0, 1.0);
        let body_el: Element<'a, Message> = if content_alpha > 0.01 {
            container(build_body(content_alpha))
                .width(Length::Fill)
                .padding(Padding {
                    top: 6.0 * t,
                    right: 22.0,
                    bottom: 18.0 * t,
                    left: 48.0,
                })
                .into()
        } else {
            Space::new().height(0).into()
        };

        let body_height = if t > 0.995 && app.motion.guide_sections[index].is_settled() {
            Length::Shrink
        } else {
            Length::Fixed((approx_body_h * t).max(0.0))
        };

        card_col = card_col.push(
            container(body_el)
                .width(Length::Fill)
                .height(body_height)
                .clip(true),
        );
    }

    container(card_col)
        .width(Length::Fill)
        .style(card_surface)
        .into()
}

fn info_point<'a>(heading: &'static str, body: &'static str, alpha: f32) -> Element<'a, Message> {
    column![
        text(heading)
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(with_alpha(INK, alpha)),
        text(body)
            .size(13)
            .font(FONT_REGULAR)
            .color(with_alpha(INK_SECONDARY, alpha)),
    ]
    .spacing(3)
    .width(Length::Fill)
    .into()
}

fn render_section_space_saving<'a>(alpha: f32) -> Element<'a, Message> {
    column![
        info_point(
            "Normal extractors need 2x drive space",
            "If you download a 100 GB game in parts, traditional apps keep the full 100 GB archive untouched while creating another 100 GB folder of extracted files — requiring 200 GB of free space.",
            alpha,
        ),
        info_point(
            "Multi-part .rar, .7z, and split .zip — deletes finished parts automatically",
            "Once extraction finishes reading volume 1 and moves cleanly into volume 2, StreamZip deletes volume 1 right away. By the time volume 76 finishes, almost all archive parts have already been cleared to make room for the unpacked files.",
            alpha,
        ),
        info_point(
            "Single huge .zip files — Windows NTFS hole-punching",
            "On standard Windows NTFS drives, StreamZip releases the disk sectors belonging to each file inside the .zip immediately as it extracts, shrinking disk usage in real time before deleting the remaining container at the end.",
            alpha,
        ),
        info_point(
            "Single .rar and .tar.gz archives",
            "Single solid streams cannot safely have their front bytes erased mid-decompression, so those delete right after extraction succeeds (unless you turn on Keep original archive files).",
            alpha,
        ),
    ]
    .spacing(12)
    .into()
}

fn render_section_sources<'a>(alpha: f32) -> Element<'a, Message> {
    column![
        info_point(
            "1. From Computer (.rar, .zip, .7z, .tar.gz, .txt)",
            "Drag any supported archive or text file of URLs directly onto StreamZip, or click Choose Archive. For multi-part archives like Game.part01.rar, Game.r00, or Game.7z.001, just pick part 1 — StreamZip finds and sorts every volume automatically.",
            alpha,
        ),
        info_point(
            "2. Clipboard Links",
            "Copy a batch of direct http:// or https:// links from your browser or download manager. Opening Clipboard Links automatically extracts URLs, removes duplicates, sorts them naturally, and shows a preview before downloading.",
            alpha,
        ),
        info_point(
            "3. Links or Pattern",
            "Paste links (one per line; blank lines and # comments are ignored) or type one numbered pattern with braces like https://example.com/Pack.part{01..76}.rar. Leading zeros are preserved automatically.",
            alpha,
        ),
    ]
    .spacing(12)
    .into()
}

fn render_section_options<'a>(alpha: f32) -> Element<'a, Message> {
    column![
        info_point(
            "Check files for errors before unpacking",
            "Runs a quick pre-flight integrity test before deleting anything. Turn this off if you want maximum speed immediately; leave it on if you want bad downloads caught upfront before space cleanup begins.",
            alpha,
        ),
        info_point(
            "Keep the original archive files afterward",
            "Turns off delete-as-you-go so your downloaded parts and archives stay on your drive alongside the unpacked folder.",
            alpha,
        ),
        info_point(
            "Save progress checkpoint file",
            "Keeps the small .strzip.journal.json resume log after unpacking finishes. Mid-run recovery is always automatic even when this switch is off.",
            alpha,
        ),
        info_point(
            "Simultaneous downloads & Hide per-file logs (Preferences)",
            "Set how many archive parts download concurrently (default 4, range 1–16). Turn on Skip per-file log for max speed when extracting archives with tens of thousands of tiny files.",
            alpha,
        ),
    ]
    .spacing(12)
    .into()
}

fn render_section_resilience<'a>(alpha: f32) -> Element<'a, Message> {
    column![
        info_point(
            "Unattended downloads & internet drops",
            "Parts stream straight to <filename>.downloading on disk (never buffered in RAM). If Wi-Fi drops, stalls, or hits transient errors, StreamZip pauses and waits patiently with exponential backoff, resuming from the exact downloaded byte using HTTP Range (206 Partial Content) as soon as connectivity returns.",
            alpha,
        ),
        info_point(
            "Safe Stop & Power Management",
            "StreamZip asks Windows not to go to sleep while downloading or unpacking. Clicking Stop Safely (or pressing Q / Ctrl+C in Terminal View) stops cleanly after current disk writes finish, keeping partial .downloading parts and extraction journals ready to resume next run.",
            alpha,
        ),
    ]
    .spacing(12)
    .into()
}

fn cli_example_row<'a>(
    app: &StreamZipGui,
    idx: usize,
    ctrl: ControlId,
    cmd: &'static str,
    desc: &'static str,
    alpha: f32,
) -> Element<'a, Message> {
    let hover = app.motion.hover(ctrl);
    let recently_copied = app.copied_cmd_idx == Some(idx) && app.motion.copy_flash.value > 0.05;
    let label = if recently_copied { "Copied" } else { "Copy" };
    let text_col = if recently_copied {
        with_alpha(SAGE, alpha)
    } else {
        with_alpha(COBALT, alpha)
    };

    let copy_btn = mouse_area(
        button(text(label).size(12).font(FONT_MEDIUM).color(text_col))
            .padding([5, 12])
            .style(secondary_pill_alpha(hover, recently_copied, alpha))
            .on_press(Message::CopyTextSnippet(idx, cmd.to_string())),
    )
    .on_enter(Message::HoverControl(ctrl, true))
    .on_exit(Message::HoverControl(ctrl, false))
    .interaction(Interaction::Pointer);

    container(
        row![
            column![
                text(cmd)
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(with_alpha(INK, alpha)),
                text(desc)
                    .size(12)
                    .font(FONT_REGULAR)
                    .color(with_alpha(INK_SECONDARY, alpha)),
            ]
            .spacing(3)
            .width(Length::Fill),
            copy_btn,
        ]
        .spacing(12)
        .align_y(Vertical::Center),
    )
    .width(Length::Fill)
    .padding([10, 14])
    .style(subtle_surface)
    .into()
}

fn render_section_cli<'a>(app: &StreamZipGui, alpha: f32) -> Element<'a, Message> {
    let flags_summary = "\
--urls <file.txt>       Download URLs listed one per line (ignores # comments)\n\
--url-pattern <pat>     Expand numbered range like https://host/File.part{01..20}.rar\n\
--clipboard             Grab HTTP/HTTPS download links from your system clipboard\n\
--download-dir <dir>    Custom staging folder (default: <output>/.strzip_downloads)\n\
--concurrency <N>       Parallel download streams (1-64, default 4)\n\
-o, --output <dir>      Destination folder for unpacked files\n\
-p, --password <pass>   Password for encrypted archives\n\
--verify-first          Verify archive integrity before deleting any volumes\n\
-k, --keep              Keep original archives & downloaded parts after unpacking\n\
--clean                 Ignore previous resume checkpoint and extract fresh\n\
--keep-journal          Keep recovery journal file after successful completion\n\
--no-log                Disable live per-file logging for peak extraction speed\n\
--no-tui                Plain console output without full-screen terminal UI\n\
--gui / --tui           Force opening Desktop GUI or Interactive Terminal TUI\n\
--config-path           Print the saved config.json location and exit";

    column![
        text("Common commands (run inside PowerShell or Command Prompt):")
            .size(13)
            .font(FONT_MEDIUM)
            .color(with_alpha(INK, alpha)),
        cli_example_row(
            app,
            0,
            ControlId::CopyCmd0,
            r#"strzip.exe "C:\Downloads\Game.part01.rar""#,
            "Unpack a local archive (auto-discovers all parts, deletes finished volumes as it goes).",
            alpha,
        ),
        cli_example_row(
            app,
            1,
            ControlId::CopyCmd1,
            r#"strzip.exe --urls links.txt -o "D:\Games" --concurrency 6"#,
            "Download every link in links.txt using 6 parallel streams, unpack into D:\\Games, then clean up downloads.",
            alpha,
        ),
        cli_example_row(
            app,
            2,
            ControlId::CopyCmd2,
            r#"strzip.exe --url-pattern "https://example.com/Pack.part{01..24}.rar""#,
            "Expand parts 01 through 24 automatically, download, and unpack into one folder.",
            alpha,
        ),
        cli_example_row(
            app,
            3,
            ControlId::CopyCmd3,
            "strzip.exe --clipboard --verify-first",
            "Read links from clipboard, check archive integrity upfront, then unpack cleanly.",
            alpha,
        ),
        cli_example_row(
            app,
            4,
            ControlId::CopyCmd4,
            "strzip.exe --tui",
            "Open the full-screen terminal interface directly from any command line.",
            alpha,
        ),
        text("All CLI options:")
            .size(13)
            .font(FONT_MEDIUM)
            .color(with_alpha(INK, alpha)),
        container(
            text(flags_summary)
                .size(12.5)
                .font(FONT_REGULAR)
                .color(with_alpha(INK_SECONDARY, alpha)),
        )
        .width(Length::Fill)
        .padding([12, 14])
        .style(subtle_surface),
    ]
    .spacing(10)
    .into()
}

fn render_section_faq<'a>(alpha: f32) -> Element<'a, Message> {
    column![
        info_point(
            "Q: Why did my .part01.rar and .part02.rar files disappear while extracting?",
            "That is StreamZip working normally! As soon as a volume finishes unpacking, it removes that finished part to free space for what comes next. Turn on 'Keep the original archive files afterward' before starting if you want to keep them.",
            alpha,
        ),
        info_point(
            "Q: Why wasn't space freed mid-way on a single .zip file on my USB flash drive?",
            "Real-time sparse hole-punching requires Windows NTFS. Drives formatted as exFAT or FAT32 do not support NTFS sparse files, so StreamZip unpacks safely and deletes the .zip once finished.",
            alpha,
        ),
        info_point(
            "Q: How do I switch whether double-clicking strzip.exe opens Desktop Window or Terminal UI?",
            "Open Preferences at the top of this window (or Settings in Terminal View) and pick your Default view when opening StreamZip. Your choice saves automatically.",
            alpha,
        ),
    ]
    .spacing(12)
    .into()
}
