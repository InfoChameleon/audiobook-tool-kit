//! Look and feel: a Breeze-Dark-like palette, widget styles, icons and small
//! reusable widgets shared by every tab.

use iced::widget::{
    button, checkbox, container, slider, pick_list, progress_bar, row, rule, scrollable,
    svg, text, text_editor, text_input, Svg,
};
use iced::{border, Alignment, Background, Border, Color, Element, Font, Length, Shadow, Theme};

const fn rgb(hex: u32) -> Color {
    Color::from_rgb(
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
    )
}

pub const WINDOW: Color = rgb(0x202326);
pub const VIEW: Color = rgb(0x141618);
pub const RAISED: Color = rgb(0x292c30);
pub const HOVER: Color = rgb(0x31363b);
pub const BORDER: Color = rgb(0x4c4e51);
pub const BORDER_STRONG: Color = rgb(0x6e7175);
pub const TEXT: Color = rgb(0xfcfcfc);
pub const TEXT_DIM: Color = rgb(0xa1a3a5);
pub const PLACEHOLDER: Color = rgb(0x6e7175);
pub const ACCENT: Color = rgb(0x3daee9);
pub const SELECTION: Color = Color { r: 0.24, g: 0.68, b: 0.91, a: 0.28 };
pub const OK: Color = rgb(0x27ae60);
pub const ICON_GREEN: Color = rgb(0x2ecc71);
pub const ERROR: Color = rgb(0xda4453);
pub const WARN: Color = rgb(0xf67400);

pub const FONT: Font = Font::with_name("Noto Sans");
pub const RADIUS: f32 = 4.0;

pub fn theme() -> Theme {
    Theme::custom(
        "Breeze Dark".to_string(),
        iced::theme::Palette { background: WINDOW, text: TEXT, primary: ACCENT, success: OK, danger: ERROR },
    )
}

fn bordered(color: Color) -> Border {
    Border { color, width: 1.0, radius: RADIUS.into() }
}

// ---------------------------------------------------------------------------
// Widget styles
// ---------------------------------------------------------------------------

/// Standard push button (Clear, Search, Rename…).
pub fn button_style(_: &Theme, status: button::Status) -> button::Style {
    let (bg, border, fg) = match status {
        button::Status::Active => (RAISED, BORDER, TEXT),
        button::Status::Hovered => (HOVER, ACCENT, TEXT),
        button::Status::Pressed => (WINDOW, ACCENT, TEXT),
        button::Status::Disabled => (RAISED, RAISED, PLACEHOLDER),
    };
    button::Style { background: Some(bg.into()), text_color: fg, border: bordered(border), shadow: Shadow::default() }
}

/// Default action (Confirm / Rename when armed).
pub fn button_primary(theme: &Theme, status: button::Status) -> button::Style {
    let mut s = button_style(theme, status);
    if status != button::Status::Disabled {
        s.border = bordered(ACCENT);
        s.background = Some(Color { a: 0.25, ..ACCENT }.into());
    }
    s
}

pub fn tab_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match (active, status) {
            (true, _) => RAISED,
            (false, button::Status::Hovered) => HOVER,
            (false, _) => WINDOW,
        };
        let border = match status {
            button::Status::Hovered => ACCENT,
            _ if active => BORDER_STRONG,
            _ => BORDER,
        };
        button::Style { background: Some(bg.into()), text_color: TEXT, border: bordered(border), shadow: Shadow::default() }
    }
}

/// Square icon buttons under the table.
pub fn icon_button_style(_: &Theme, status: button::Status) -> button::Style {
    let (bg, border) = match status {
        button::Status::Active => (RAISED, BORDER),
        button::Status::Hovered => (HOVER, ACCENT),
        button::Status::Pressed => (WINDOW, ACCENT),
        button::Status::Disabled => (WINDOW, WINDOW),
    };
    button::Style { background: Some(bg.into()), text_color: TEXT, border: bordered(border), shadow: Shadow::default() }
}

/// Borderless button used for table headers and inline icons.
pub fn flat_style(_: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Some(HOVER.into()),
        _ => None,
    };
    button::Style { background: bg, text_color: TEXT, border: Border::default(), shadow: Shadow::default() }
}

pub fn input_style(_: &Theme, status: text_input::Status) -> text_input::Style {
    let border = match status {
        text_input::Status::Focused => ACCENT,
        text_input::Status::Hovered => BORDER_STRONG,
        _ => BORDER,
    };
    text_input::Style {
        background: VIEW.into(),
        border: bordered(border),
        icon: TEXT_DIM,
        placeholder: PLACEHOLDER,
        value: if status == text_input::Status::Disabled { TEXT_DIM } else { TEXT },
        selection: SELECTION,
    }
}

/// Text input without its own border (used inside spin boxes and table cells).
pub fn input_bare(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut s = input_style(theme, status);
    s.border = Border::default();
    s.background = Background::Color(Color::TRANSPARENT);
    s
}

/// Inline-editable cell holding an invalid value: always outlined in red.
pub fn input_cell_error(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut s = input_style(theme, status);
    s.border = bordered(ERROR);
    s
}

/// Inline-editable table cell: invisible until hovered/focused.
pub fn input_cell(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let mut s = input_style(theme, status);
    match status {
        text_input::Status::Active | text_input::Status::Disabled => {
            s.border = Border::default();
            s.background = Background::Color(Color::TRANSPARENT);
        }
        _ => {}
    }
    s
}

pub fn editor_style(_: &Theme, status: text_editor::Status) -> text_editor::Style {
    let border = match status {
        text_editor::Status::Focused => ACCENT,
        text_editor::Status::Hovered => BORDER_STRONG,
        _ => BORDER,
    };
    text_editor::Style {
        background: VIEW.into(),
        border: bordered(border),
        icon: TEXT_DIM,
        placeholder: PLACEHOLDER,
        value: if status == text_editor::Status::Disabled { TEXT_DIM } else { TEXT },
        selection: SELECTION,
    }
}

pub fn pick_style(_: &Theme, status: pick_list::Status) -> pick_list::Style {
    let border = match status {
        pick_list::Status::Active => BORDER,
        _ => ACCENT,
    };
    pick_list::Style {
        text_color: TEXT,
        placeholder_color: PLACEHOLDER,
        handle_color: TEXT,
        background: RAISED.into(),
        border: bordered(border),
    }
}

pub fn menu_style(_: &Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: RAISED.into(),
        border: bordered(BORDER),
        text_color: TEXT,
        selected_text_color: TEXT,
        selected_background: Color { a: 0.45, ..ACCENT }.into(),
    }
}

pub fn checkbox_style(_: &Theme, status: checkbox::Status) -> checkbox::Style {
    let (checked, hovered, disabled) = match status {
        checkbox::Status::Active { is_checked } => (is_checked, false, false),
        checkbox::Status::Hovered { is_checked } => (is_checked, true, false),
        checkbox::Status::Disabled { is_checked } => (is_checked, false, true),
    };
    checkbox::Style {
        background: if checked { Color { a: 0.3, ..ACCENT }.into() } else { VIEW.into() },
        icon_color: TEXT,
        border: Border {
            color: if hovered || checked { ACCENT } else { BORDER_STRONG },
            width: 1.0,
            radius: 3.0.into(),
        },
        text_color: Some(if disabled { PLACEHOLDER } else { TEXT }),
    }
}

pub fn table_frame(_: &Theme) -> container::Style {
    container::Style { background: Some(VIEW.into()), border: bordered(BORDER), ..Default::default() }
}

/// Table frame while files are dragged over the window.
pub fn table_frame_drop(_: &Theme) -> container::Style {
    container::Style {
        background: Some(VIEW.into()),
        border: Border { color: ACCENT, width: 2.0, radius: RADIUS.into() },
        ..Default::default()
    }
}

pub fn table_header(_: &Theme) -> container::Style {
    container::Style {
        background: Some(RAISED.into()),
        border: Border { color: BORDER, width: 0.0, radius: border::radius(0.0).top(RADIUS) },
        ..Default::default()
    }
}

pub fn row_style(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: selected.then(|| SELECTION.into()),
        ..Default::default()
    }
}

/// Outlined group box (the rename options panel).
pub fn group_box(_: &Theme) -> container::Style {
    container::Style { background: None, border: bordered(BORDER), ..Default::default() }
}

/// The frame of a spin box (number input with − / + buttons).
pub fn spin_frame(_: &Theme) -> container::Style {
    container::Style { background: Some(VIEW.into()), border: bordered(BORDER), ..Default::default() }
}

pub fn separator(_: &Theme) -> rule::Style {
    rule::Style { color: BORDER, width: 1, radius: 0.0.into(), fill_mode: rule::FillMode::Full }
}

pub fn separator_active(_: &Theme) -> rule::Style {
    rule::Style { color: ACCENT, width: 2, radius: 0.0.into(), fill_mode: rule::FillMode::Full }
}

/// Background of tooltip popups.
pub fn tooltip_box(_: &Theme) -> container::Style {
    container::Style {
        background: Some(RAISED.into()),
        border: bordered(BORDER_STRONG),
        text_color: Some(TEXT),
        ..Default::default()
    }
}

pub fn slider_style(_: &Theme, status: slider::Status) -> slider::Style {
    let handle = match status {
        slider::Status::Active => TEXT,
        slider::Status::Hovered | slider::Status::Dragged => ACCENT,
    };
    slider::Style {
        rail: slider::Rail {
            backgrounds: (ACCENT.into(), BORDER.into()),
            width: 4.0,
            border: Border { radius: 2.0.into(), ..Border::default() },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 7.0 },
            background: handle.into(),
            border_width: 1.0,
            border_color: BORDER_STRONG,
        },
    }
}

pub fn progress_style(_: &Theme) -> progress_bar::Style {
    progress_bar::Style { background: VIEW.into(), bar: ACCENT.into(), border: bordered(BORDER) }
}

pub fn scroll_style(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut s = scrollable::default(theme, status);
    let scroller = |rail: &mut scrollable::Rail| {
        rail.background = None;
        rail.border = Border::default();
        rail.scroller.color = BORDER_STRONG;
        rail.scroller.border = Border { radius: 3.0.into(), ..Border::default() };
    };
    scroller(&mut s.vertical_rail);
    scroller(&mut s.horizontal_rail);
    s
}

// ---------------------------------------------------------------------------
// Icons (inline SVG, tinted at draw time)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Plus,
    Minus,
    Clear,
    FolderPlus,
    SortDown,
    SortUp,
    Lock,
    Unlock,
    Audio,
    Up,
    Down,
    Play,
    Pause,
}

impl Icon {
    fn source(self) -> &'static str {
        match self {
            Icon::Plus => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M7.25 2h1.5v5.25H14v1.5H8.75V14h-1.5V8.75H2v-1.5h5.25z"/></svg>"##,
            Icon::Minus => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M2 7.25h12v1.5H2z"/></svg>"##,
            Icon::Clear => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><mask id="m"><rect width="16" height="16" fill="#fff"/><path d="M7.2 5.6l4 4.8M11.2 5.6l-4 4.8" stroke="#000" stroke-width="1.7" stroke-linecap="round"/></mask><path mask="url(#m)" d="M5 3h9a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 14 13H5L.6 8z"/></svg>"##,
            Icon::FolderPlus => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M1.5 3.5h4.3l1.5 1.5h7.2v8.5h-13z" fill="none" stroke="#000" stroke-width="1.3" stroke-linejoin="round"/><path d="M7.4 6.6h1.2v1.9h1.9v1.2H8.6v1.9H7.4V9.7H5.5V8.5h1.9z"/></svg>"##,
            Icon::SortDown => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 6h9L8 11z"/></svg>"##,
            Icon::SortUp => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 10.5h9L8 5.5z"/></svg>"##,
            Icon::Lock => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3" y="7" width="10" height="7.5" rx="1.2"/><path d="M5 7V5a3 3 0 0 1 6 0v2" fill="none" stroke="#000" stroke-width="1.6"/></svg>"##,
            Icon::Unlock => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3" y="7" width="10" height="7.5" rx="1.2" fill="none" stroke="#000" stroke-width="1.3"/><path d="M5 7V5a3 3 0 0 1 5.8-1" fill="none" stroke="#000" stroke-width="1.3"/></svg>"##,
            Icon::Audio => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3 1.5h6.5l3.5 3.5v9.5H3z" fill="none" stroke="#000" stroke-width="1.2" stroke-linejoin="round"/><path d="M7 6.2h3.2v1.5H8.3v3.6a1.6 1.6 0 1 1-1.3-1.55z"/></svg>"##,
            Icon::Up => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 10l4.5-4.5 4.5 4.5" fill="none" stroke="#000" stroke-width="1.6"/></svg>"##,
            Icon::Play => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4.5 2.8v10.4a.6.6 0 0 0 .9.5l8.3-5.2a.6.6 0 0 0 0-1L5.4 2.3a.6.6 0 0 0-.9.5z"/></svg>"##,
            Icon::Pause => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="3.5" y="2.5" width="3.2" height="11" rx="0.8"/><rect x="9.3" y="2.5" width="3.2" height="11" rx="0.8"/></svg>"##,
            Icon::Down => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 6l4.5 4.5L12.5 6" fill="none" stroke="#000" stroke-width="1.6"/></svg>"##,
        }
    }

    pub fn view<'a>(self, size: f32, color: Color) -> Svg<'a> {
        svg(svg::Handle::from_memory(self.source().as_bytes()))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .style(move |_, _| svg::Style { color: Some(color) })
    }
}

// ---------------------------------------------------------------------------
// Reusable widgets
// ---------------------------------------------------------------------------

pub fn push_button<'a, M: Clone + 'a>(label: &'a str, on_press: Option<M>) -> button::Button<'a, M> {
    button(text(label).size(14).align_x(Alignment::Center))
        .padding([6, 14])
        .style(button_style)
        .on_press_maybe(on_press)
}

pub fn icon_button<'a, M: Clone + 'a>(icon: Icon, on_press: Option<M>) -> button::Button<'a, M> {
    let color = if on_press.is_some() { TEXT } else { PLACEHOLDER };
    button(icon.view(16.0, color)).padding(4).style(icon_button_style).on_press_maybe(on_press)
}

pub fn input<'a, M: Clone + 'a>(
    placeholder: &str,
    value: &str,
    on_input: Option<impl Fn(String) -> M + 'a>,
) -> text_input::TextInput<'a, M> {
    text_input(placeholder, value)
        .size(14)
        .padding([6, 9])
        .style(input_style)
        .on_input_maybe(on_input)
}

pub fn label<'a>(s: &'a str) -> iced::widget::Text<'a> {
    text(s).size(14).color(TEXT)
}

/// A right-aligned label followed by a widget: the "Title: [______]" pattern.
pub fn form_row<'a, M: 'a>(
    caption: &'a str,
    label_width: f32,
    widget: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    row![
        text(caption).size(14).width(Length::Fixed(label_width)).align_x(Alignment::End),
        widget.into(),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

pub fn pick<'a, T, M>(
    options: &'a [T],
    selected: Option<T>,
    on_select: impl Fn(T) -> M + 'a,
) -> pick_list::PickList<'a, T, &'a [T], T, M>
where
    T: ToString + PartialEq + Clone + 'a,
    M: Clone + 'a,
{
    pick_list(options, selected, on_select)
        .text_size(14)
        .padding([6, 10])
        .style(pick_style)
        .menu_style(menu_style)
}

pub fn check<'a, M: 'a>(caption: &'a str, value: bool, on_toggle: Option<impl Fn(bool) -> M + 'a>) -> checkbox::Checkbox<'a, M> {
    checkbox(caption, value)
        .size(16)
        .text_size(14)
        .spacing(8)
        .style(checkbox_style)
        .on_toggle_maybe(on_toggle)
}

/// Number box with − / + buttons, like the mockup's "Start number" field.
pub fn spin_box<'a, M: Clone + 'a>(
    value: &str,
    on_input: impl Fn(String) -> M + 'a,
    on_dec: Option<M>,
    on_inc: Option<M>,
) -> Element<'a, M> {
    let step = |icon: Icon, msg: Option<M>| {
        let color = if msg.is_some() { TEXT } else { PLACEHOLDER };
        button(icon.view(14.0, color)).padding([4, 6]).style(flat_style).on_press_maybe(msg)
    };
    container(
        row![
            text_input("", value)
                .size(14)
                .padding([5, 8])
                .width(Length::Fixed(56.0))
                .style(input_bare)
                .on_input(on_input),
            step(Icon::Minus, on_dec),
            step(Icon::Plus, on_inc),
        ]
        .align_y(Alignment::Center)
        .padding([0, 2]),
    )
    .style(spin_frame)
    .into()
}

/// Small accent dot marking a field with unsaved edits.
pub fn edited_dot<'a, M: 'a>(visible: bool) -> Element<'a, M> {
    let dot = container(iced::widget::Space::new(Length::Fixed(6.0), Length::Fixed(6.0))).style(move |_| container::Style {
        background: visible.then(|| ACCENT.into()),
        border: Border { radius: 3.0.into(), ..Border::default() },
        ..Default::default()
    });
    container(dot).width(Length::Fixed(10.0)).center_x(Length::Fixed(10.0)).into()
}

pub fn dim<'a>(s: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(s).size(13).color(TEXT_DIM)
}
