// Release builds on Windows are GUI apps: no console window behind them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audnex;
mod chapters;
mod convert;
mod media;
mod merge;
mod metadata;
mod platform;
mod player;
mod rename;
mod rule;
mod style;
mod textfit;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::event::{self, Event};
use iced::futures::stream::{self, StreamExt};
use iced::keyboard::{self, key::Named, Key};
use iced::mouse;
use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, mouse_area, row, scrollable,
    text, vertical_rule, Column, Row, Space,
};
use iced::{window, Alignment, Element, Length, Pixels, Subscription, Task};

use media::Probe;
use style::{Icon, TEXT, TEXT_DIM};

pub fn main() -> iced::Result {
    prefer_x11_for_drag_and_drop();
    iced::application("Audiobook Multi-tool", App::update, App::view)
        .theme(|_| style::theme())
        .settings(iced::Settings {
            // Bundled so the UI looks the same everywhere (Windows rarely has Noto Sans).
            fonts: vec![std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/NotoSans-Regular.ttf").as_slice())],
            default_font: style::FONT,
            default_text_size: Pixels(14.0),
            antialiasing: true,
            ..Default::default()
        })
        .subscription(App::subscription)
        .window(iced::window::Settings {
            size: iced::Size::new(WINDOW_WIDTH, 880.0),
            icon: iced::window::icon::from_file_data(include_bytes!("../assets/icon.png"), None).ok(),
            platform_specific: platform_window_settings(),
            ..Default::default()
        })
        .run_with(App::new)
}

/// Per-platform window options.
fn platform_window_settings() -> iced::window::settings::PlatformSpecific {
    #[cfg(target_os = "linux")]
    {
        iced::window::settings::PlatformSpecific {
            // Matches StartupWMClass and the icon name in the .desktop launcher.
            // No dashes on purpose: KDE turns an unknown "a-b" icon name into "a",
            // and Breeze ships an "audiobook" icon that would be used instead.
            application_id: "AudiobookMultiTool".into(),
            ..Default::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Windows/macOS defaults (Windows: native file drag-and-drop is on).
        iced::window::settings::PlatformSpecific::default()
    }
}

/// winit 0.30 (used by Iced 0.13) only delivers file drag-and-drop events on
/// X11; its Wayland backend never reports drops. When an X server (XWayland)
/// is available we therefore run through it so dropping files works.
/// Set ABMT_WAYLAND=1 to force native Wayland (drag-and-drop will not work).
fn prefer_x11_for_drag_and_drop() {
    #[cfg(target_os = "linux")]
    {
        let has = |v: &str| std::env::var_os(v).is_some_and(|s| !s.is_empty());
        if !has("ABMT_WAYLAND") && has("DISPLAY") && has("WAYLAND_DISPLAY") {
            // Called first thing in main, before any other thread exists.
            std::env::remove_var("WAYLAND_DISPLAY");
        }
    }
}

// ---------------------------------------------------------------------------
// Shared file list
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AudioFile {
    pub id: u64,
    pub path: PathBuf,
    pub probe: Option<Result<Probe, String>>,
    /// Bumped each time the file is (re)probed, so views can reload.
    pub generation: u64,
}

impl AudioFile {
    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn stem(&self) -> String {
        self.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn info(&self) -> Option<&Probe> {
        self.probe.as_ref().and_then(|p| p.as_ref().ok())
    }

    pub fn duration(&self) -> f64 {
        self.info().map(|p| p.duration).unwrap_or(0.0)
    }

    /// First non-empty tag among `keys`.
    pub fn tag(&self, keys: &[&str]) -> String {
        self.info()
            .and_then(|p| keys.iter().find_map(|k| p.tags.get(*k).filter(|v| !v.trim().is_empty())))
            .cloned()
            .unwrap_or_default()
    }

    pub fn book_title(&self) -> String {
        self.tag(&["album", "title"])
    }

    pub fn book_author(&self) -> String {
        self.tag(&["artist", "album_artist"])
    }

    /// Audio bitrate in bits/s (stream bitrate, else the container's).
    pub fn bitrate(&self) -> Option<u64> {
        self.info().and_then(|p| p.bit_rate)
    }

    pub fn asin(&self) -> String {
        self.tag(&["asin", "audible_asin"])
    }
}

/// The files a tool works on: the selected rows, or every row when nothing is selected.
pub fn targets<'a>(files: &'a [AudioFile], selected: &HashSet<u64>) -> Vec<&'a AudioFile> {
    if selected.is_empty() {
        files.iter().collect()
    } else {
        files.iter().filter(|f| selected.contains(&f.id)).collect()
    }
}

pub fn target_label(files: &[AudioFile], selected: &HashSet<u64>) -> String {
    let n = targets(files, selected).len();
    match (selected.is_empty(), n) {
        (_, 0) => "No files".into(),
        (true, 1) => "The only file".into(),
        (true, n) => format!("All {n} files"),
        (false, 1) => "1 selected file".into(),
        (false, n) => format!("{n} selected files"),
    }
}

// File dialogs -------------------------------------------------------------

pub async fn pick_audio_files() -> Vec<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Add audio files")
        .add_filter("Audio", media::AUDIO_EXTENSIONS)
        .pick_files()
        .await
        .map(|v| v.into_iter().map(|h| h.path().to_path_buf()).collect())
        .unwrap_or_default()
}

pub async fn pick_audio_folder() -> Vec<PathBuf> {
    let Some(dir) = rfd::AsyncFileDialog::new().set_title("Add a folder of audio files").pick_folder().await
    else {
        return Vec::new();
    };
    let dir = dir.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        media::collect_audio_files(&dir, &mut out);
        out
    })
    .await
    .unwrap_or_default()
}

pub async fn pick_image() -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Choose cover image")
        .add_filter("Images", &["jpg", "jpeg", "png"])
        .pick_file()
        .await
        .map(|h| h.path().to_path_buf())
}

pub async fn pick_directory(title: &'static str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new().set_title(title).pick_folder().await.map(|h| h.path().to_path_buf())
}

pub async fn pick_save_m4b(default_name: String) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Save audiobook as")
        .add_filter("M4B audiobook", &["m4b"])
        .set_file_name(default_name)
        .save_file()
        .await
        .map(|h| {
            let p = h.path().to_path_buf();
            if media::extension_lower(&p) == "m4b" {
                p
            } else {
                let mut s = p.into_os_string();
                s.push(".m4b");
                PathBuf::from(s)
            }
        })
}

// ---------------------------------------------------------------------------
// Table description supplied by each tab
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Title,
    Author,
    Asin,
    Duration,
    Format,
    Bitrate,
}

#[derive(Debug, Clone, Copy)]
pub struct Col {
    pub title: &'static str,
    pub portion: u16,
    pub sort: Option<SortKey>,
}

/// One table cell: plain text (measured, shortened with "…" and given a
/// tooltip when it doesn't fit) or an arbitrary widget.
pub enum Cell<'a> {
    Text { text: String, color: iced::Color, size: f32 },
    Widget(Element<'a, Message>),
}

impl<'a> Cell<'a> {
    pub fn colored(text: impl Into<String>, color: iced::Color, size: f32) -> Self {
        Cell::Text { text: text.into(), color, size }
    }
}

pub struct TableSpec<'a> {
    pub name_portion: u16,
    pub columns: Vec<Col>,
    /// Extra cells per file id, one per entry in `columns`.
    pub cells: HashMap<u64, Vec<Cell<'a>>>,
    /// Rows that aren't files (e.g. chapters), with the empty-table message.
    /// When set, `columns` are all the columns (no automatic Name column).
    pub rows: Option<(Vec<CustomRow<'a>>, &'static str)>,
}

pub struct CustomRow<'a> {
    pub selected: bool,
    pub on_press: Message,
    pub cells: Vec<Cell<'a>>,
    /// Shows a play/pause button for this row on playable tabs.
    pub play: Option<PlayKey>,
}

/// What a play/pause button controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayKey {
    File(u64),
    /// Chapter `index` of file `id` (as listed on the Edit Chapters tab).
    Chapter(u64, usize),
}

impl PlayKey {
    fn file(self) -> u64 {
        match self {
            PlayKey::File(id) | PlayKey::Chapter(id, _) => id,
        }
    }

    fn toggle_message(self) -> Message {
        match self {
            PlayKey::File(id) => Message::PlayToggle(id),
            PlayKey::Chapter(_, i) => Message::PlayChapter(i),
        }
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Rename,
    Metadata,
    Chapters,
    Merge,
    Convert,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::Rename, Tab::Metadata, Tab::Chapters, Tab::Merge, Tab::Convert];

    fn label(self) -> &'static str {
        match self {
            Tab::Rename => "File Rename",
            Tab::Metadata => "Metadata",
            Tab::Chapters => "Edit Chapters",
            Tab::Merge => "Merge to Chapterized M4B",
            Tab::Convert => "Convert to M4B",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    ToolCheck(Result<(), String>),
    TabSelected(Tab),
    AddFiles,
    AddFolder,
    FilesPicked(Vec<PathBuf>),
    Dropped(PathBuf),
    DragHover(bool),
    Probed(u64, Result<Probe, String>),
    Reprobe(Vec<u64>),
    RowClicked(u64),
    Modifiers(keyboard::Modifiers),
    SelectAll,
    SelectNone,
    RemoveSelected,
    ClearAll,
    Sort(SortKey),
    MoveSelected { up: bool },
    WindowResized(f32),
    ColumnDragStart(usize),
    ColumnDragMove(f32),
    ColumnDragEnd,
    PlayToggle(u64),
    /// Play/pause chapter `i` of the file shown on the Edit Chapters tab.
    PlayChapter(usize),
    /// Event from player run `run` of file `id`.
    Player { id: u64, run: u64, event: player::PlayerEvent },
    SeekDrag(f64),
    SeekCommit,
    PlayerTick,
    /// The pointer entered (Some) or left (None) a row's play button.
    HoverPlayButton(Option<PlayKey>),
    /// The pointer entered or left the transport bar.
    HoverTransport(bool),
    /// A mouse press was handled by some widget (button, tab, field, row…).
    WidgetPressed,
    Rename(rename::Msg),
    Meta(metadata::Msg),
    Chapters(chapters::Msg),
    Merge(merge::Msg),
    Convert(convert::Msg),
}

struct App {
    files: Vec<AudioFile>,
    next_id: u64,
    selected: HashSet<u64>,
    anchor: Option<u64>,
    modifiers: keyboard::Modifiers,
    sort: Option<(SortKey, bool)>,
    tab: Tab,
    tools: Option<Result<(), String>>,
    drag_hover: bool,
    window_width: f32,
    /// Per-tab pixel widths for every column except the last (which fills).
    /// Absent until the user resizes a column on that tab.
    col_widths: HashMap<Tab, Vec<f32>>,
    col_drag: Option<ColDrag>,
    last_handle_press: Option<(usize, Instant)>,
    playing: Option<Playing>,
    play_error: Option<String>,
    hover_play_button: Option<PlayKey>,
    hover_transport: bool,
    /// Pause by suspending the player process (Unix) rather than stopping it (Windows).
    suspend_player: bool,
    rename: rename::RenameState,
    meta: metadata::MetadataState,
    chapters: chapters::ChaptersState,
    merge: merge::MergeState,
    convert: convert::ConvertState,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        // ABMT_TAB=rename|metadata|merge|convert picks the starting tab.
        let tab = match std::env::var("ABMT_TAB").unwrap_or_default().to_ascii_lowercase().as_str() {
            "metadata" => Tab::Metadata,
            "chapters" => Tab::Chapters,
            "merge" => Tab::Merge,
            "convert" => Tab::Convert,
            _ => Tab::Rename,
        };
        let app = App {
            files: Vec::new(),
            next_id: 1,
            selected: HashSet::new(),
            anchor: None,
            modifiers: keyboard::Modifiers::default(),
            sort: None,
            tab,
            tools: None,
            drag_hover: false,
            window_width: WINDOW_WIDTH,
            col_widths: HashMap::new(),
            col_drag: None,
            last_handle_press: None,
            playing: None,
            play_error: None,
            hover_play_button: None,
            hover_transport: false,
            suspend_player: platform::CAN_SUSPEND_PLAYER,
            rename: Default::default(),
            meta: Default::default(),
            chapters: Default::default(),
            merge: Default::default(),
            convert: Default::default(),
        };
        let mut tasks = vec![Task::perform(media::check_tools(), Message::ToolCheck)];
        let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        if !args.is_empty() {
            let mut paths = Vec::new();
            for a in args {
                if a.is_dir() {
                    media::collect_audio_files(&a, &mut paths);
                } else {
                    paths.push(a);
                }
            }
            tasks.push(Task::done(Message::FilesPicked(paths)));
        }
        (app, Task::batch(tasks))
    }

    fn subscription(&self) -> Subscription<Message> {
        let base = event::listen_with(|event, status, _window| match event {
            Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(size.width)),
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => Some(Message::Modifiers(m)),
            Event::Window(window::Event::FileDropped(path)) => Some(Message::Dropped(path)),
            Event::Window(window::Event::FileHovered(_)) => Some(Message::DragHover(true)),
            Event::Window(window::Event::FilesHoveredLeft) => Some(Message::DragHover(false)),
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if status == event::Status::Ignored =>
            {
                match key.as_ref() {
                    Key::Named(Named::Delete) => Some(Message::RemoveSelected),
                    Key::Named(Named::Escape) => Some(Message::SelectNone),
                    Key::Character("a") if modifiers.command() => Some(Message::SelectAll),
                    _ => None,
                }
            }
            _ => None,
        });
        let base = if self.playing.is_some() {
            let presses = event::listen_with(|event, status, _window| match event {
                Event::Mouse(mouse::Event::ButtonPressed(_)) if status == event::Status::Captured => {
                    Some(Message::WidgetPressed)
                }
                _ => None,
            });
            Subscription::batch([base, presses])
        } else {
            base
        };
        let ticking = self.playing.as_ref().is_some_and(|p| p.since.is_some());
        let base = if ticking {
            Subscription::batch([base, iced::time::every(Duration::from_millis(250)).map(|_| Message::PlayerTick)])
        } else {
            base
        };
        if self.col_drag.is_none() {
            return base;
        }
        let dragging = event::listen_with(|event, _status, _window| match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::ColumnDragMove(position.x)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::ColumnDragEnd),
            _ => None,
        });
        Subscription::batch([base, dragging])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        self.selected.retain(|id| self.files.iter().any(|f| f.id == *id));
        if self.playing.as_ref().is_some_and(|p| !self.files.iter().any(|f| f.id == p.id)) {
            self.stop_playback();
        }
        self.meta.sync(&self.files, &self.selected);
        self.chapters.sync(&self.files, &self.selected);
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ToolCheck(r) => self.tools = Some(r),
            Message::TabSelected(t) => self.tab = t,
            Message::AddFiles => return Task::perform(pick_audio_files(), Message::FilesPicked),
            Message::AddFolder => return Task::perform(pick_audio_folder(), Message::FilesPicked),
            Message::FilesPicked(paths) => return self.add_paths(paths),
            Message::DragHover(on) => self.drag_hover = on,
            Message::Dropped(path) => {
                self.drag_hover = false;
                let mut paths = Vec::new();
                if path.is_dir() {
                    media::collect_audio_files(&path, &mut paths);
                } else if media::is_audio(&path) {
                    paths.push(path);
                }
                return self.add_paths(paths);
            }
            Message::Probed(id, result) => {
                if let Some(f) = self.files.iter_mut().find(|f| f.id == id) {
                    f.probe = Some(result);
                    f.generation += 1;
                }
                // A file played before its duration was known gets it now.
                if let Some(p) = self.playing.as_mut().filter(|p| p.id == id) {
                    if let Some(d) = self.files.iter().find(|f| f.id == id).map(|f| f.duration()).filter(|d| *d > 0.0) {
                        p.duration = d;
                        if p.chapter.is_none() {
                            p.range = (0.0, d);
                        }
                    }
                }
            }
            Message::Reprobe(ids) => {
                let jobs: Vec<(u64, PathBuf)> = self
                    .files
                    .iter()
                    .filter(|f| ids.contains(&f.id))
                    .map(|f| (f.id, f.path.clone()))
                    .collect();
                return probe_task(jobs);
            }
            Message::Modifiers(m) => self.modifiers = m,
            Message::RowClicked(id) => self.click(id),
            Message::SelectAll => self.selected = self.files.iter().map(|f| f.id).collect(),
            Message::SelectNone => self.selected.clear(),
            Message::RemoveSelected => {
                if !self.selected.is_empty() && !self.busy() {
                    self.files.retain(|f| !self.selected.contains(&f.id));
                    self.selected.clear();
                }
            }
            Message::ClearAll => {
                if !self.busy() {
                    self.files.clear();
                    self.selected.clear();
                }
            }
            Message::Sort(key) => {
                let ascending = match self.sort {
                    Some((k, asc)) if k == key => !asc,
                    _ => true,
                };
                self.sort = Some((key, ascending));
                self.sort_files(key, ascending);
            }
            Message::MoveSelected { up } => self.move_selected(up),
            Message::WindowResized(w) => self.window_width = w,
            Message::ColumnDragStart(col) => {
                let now = Instant::now();
                if let Some((c, t)) = self.last_handle_press {
                    if c == col && now.duration_since(t) < Duration::from_millis(400) {
                        // Double-click on a divider: back to the default layout.
                        self.col_widths.remove(&self.tab);
                        self.col_drag = None;
                        self.last_handle_press = None;
                        return Task::none();
                    }
                }
                self.last_handle_press = Some((col, now));
                let widths = self.current_widths();
                if let Some(&start_width) = widths.get(col) {
                    self.col_widths.insert(self.tab, widths);
                    self.col_drag = Some(ColDrag { col, start_x: None, start_width });
                }
            }
            Message::ColumnDragMove(x) => {
                let avail = self.cells_width(self.column_portions().len());
                if let (Some(d), Some(widths)) = (self.col_drag.as_mut(), self.col_widths.get_mut(&self.tab)) {
                    let start = *d.start_x.get_or_insert(x);
                    let others: f32 = widths.iter().enumerate().filter(|(i, _)| *i != d.col).map(|(_, w)| w).sum();
                    let max = (avail - others - MIN_LAST_COLUMN).max(MIN_COLUMN);
                    widths[d.col] = (d.start_width + x - start).clamp(MIN_COLUMN, max);
                }
            }
            Message::ColumnDragEnd => self.col_drag = None,
            Message::PlayToggle(id) => return self.toggle_or_start(PlayKey::File(id), (0.0, f64::INFINITY)),
            Message::PlayChapter(i) => {
                self.chapters.commit_pending(&self.files);
                let (Some(file), Some(span)) = (self.chapters.current_file(), self.chapters.chapter_span(i)) else {
                    return Task::none();
                };
                return self.toggle_or_start(PlayKey::Chapter(file, i), span);
            }
            Message::Player { id, run, event } => {
                let current = self.playing.as_ref().is_some_and(|p| p.id == id && p.run == run);
                if !current {
                    return Task::none(); // from a run we already replaced
                }
                match event {
                    player::PlayerEvent::Started(pid) => {
                        let p = self.playing.as_mut().unwrap();
                        p.pid = Some(pid);
                        if p.paused {
                            player::set_paused(pid, true); // paused while it was starting
                        } else {
                            p.since = Some(Instant::now());
                        }
                    }
                    player::PlayerEvent::Finished(result) => {
                        self.playing = None;
                        if let Err(e) = result {
                            self.play_error = Some(e);
                        }
                    }
                }
            }
            Message::SeekDrag(v) => {
                if let Some(p) = self.playing.as_mut() {
                    p.drag = Some(v);
                }
            }
            Message::SeekCommit => {
                let Some(p) = self.playing.as_mut() else { return Task::none() };
                let Some(at) = p.drag.take() else { return Task::none() };
                let (lo, hi) = p.range();
                let at = at.clamp(lo, (hi - 0.25).max(lo));
                if p.paused {
                    // Stay paused at the new spot; resuming starts the player there.
                    p.kill_run();
                    p.base = at;
                    p.played = 0.0;
                } else {
                    return self.start_run(at);
                }
            }
            Message::PlayerTick => {} // redraw the position
            Message::HoverPlayButton(key) => self.hover_play_button = key,
            Message::HoverTransport(over) => self.hover_transport = over,
            Message::WidgetPressed => {
                // Rule: while playing, clicking any control except the playing row's
                // play/pause button or the transport bar stops playback.
                let exempt = self.hover_transport
                    || self.playing.as_ref().is_some_and(|p| self.hover_play_button == Some(p.key()));
                if !exempt {
                    self.stop_playback();
                }
            }
            Message::Rename(msg) => return self.rename.update(msg, &mut self.files, &self.selected),
            Message::Meta(msg) => return self.meta.update(msg, &self.files, &self.selected),
            Message::Chapters(msg) => return self.chapters.update(msg, &self.files, self.modifiers),
            Message::Merge(msg) => return self.merge.update(msg, &self.files, &self.selected),
            Message::Convert(msg) => return self.convert.update(msg, &self.files, &self.selected),
        }
        Task::none()
    }

    /// Pauses/resumes `key` if it's what's playing; otherwise plays the
    /// `(start, end)` span of its file (end = INFINITY for the whole file).
    fn toggle_or_start(&mut self, key: PlayKey, (start, end): (f64, f64)) -> Task<Message> {
        let suspend = self.suspend_player;
        if let Some(p) = self.playing.as_mut().filter(|p| p.key() == key) {
            if p.paused {
                match p.pid {
                    Some(pid) => {
                        player::set_paused(pid, false);
                        p.paused = false;
                        p.since = Some(Instant::now());
                    }
                    // No player process (seeked while paused, or paused on a platform
                    // that pauses by stopping the player): start one at the position.
                    None if p.handle.is_none() => {
                        let at = p.position();
                        return self.start_run(at);
                    }
                    None => p.paused = false,
                }
            } else if suspend {
                p.pause_clock();
                p.paused = true;
                if let Some(pid) = p.pid {
                    player::set_paused(pid, true);
                }
            } else {
                // Stop the player; resuming restarts it at the paused position.
                p.kill_run();
                p.paused = true;
            }
            return Task::none();
        }
        self.stop_playback();
        let id = key.file();
        let Some(file) = self.files.iter().find(|f| f.id == id) else {
            return Task::none();
        };
        self.play_error = None;
        let mut playing = Playing::new(id, file.duration());
        if let PlayKey::Chapter(_, i) = key {
            playing.chapter = Some(i);
            playing.range = (start, end.min(playing.duration.max(start)));
        }
        self.playing = Some(playing);
        self.start_run(start)
    }

    fn stop_playback(&mut self) {
        if let Some(mut p) = self.playing.take() {
            p.kill_run();
        }
        // The bar disappears without an exit event, so forget the hover.
        self.hover_transport = false;
    }

    /// (Re)starts ffplay for the current file at `at` seconds.
    fn start_run(&mut self, at: f64) -> Task<Message> {
        let Some(p) = self.playing.as_mut() else { return Task::none() };
        let Some(path) = self.files.iter().find(|f| f.id == p.id).map(|f| f.path.clone()) else {
            return Task::none();
        };
        p.kill_run();
        p.run += 1;
        p.base = at;
        p.played = 0.0;
        p.paused = false;
        let (id, run) = (p.id, p.run);
        let limit = p.chapter.map(|_| (p.range.1 - at).max(0.0));
        let (task, handle) =
            Task::run(player::play(path, at, limit), move |event| Message::Player { id, run, event }).abortable();
        p.handle = Some(handle);
        task
    }

    /// Bottom-left transport for the Merge/Convert tabs while something is playing.
    fn player_bar<'a>(&'a self) -> Option<Element<'a, Message>> {
        let p = self.playing.as_ref()?;
        let file = self.files.iter().find(|f| f.id == p.id)?;
        let pos = p.drag.unwrap_or_else(|| p.position());
        let (icon, tip) = if p.paused { (Icon::Play, "Resume") } else { (Icon::Pause, "Pause") };
        let toggle = iced::widget::tooltip(
            button(icon.view(14.0, TEXT)).padding(4).style(style::icon_button_style).on_press(p.key().toggle_message()),
            container(text(tip).size(12)).padding([3, 8]).style(style::tooltip_box),
            iced::widget::tooltip::Position::Top,
        );
        let (lo, hi) = p.range();
        // Both time labels get the width of the longest time they can show
        // (the total, with every digit as a 0), so they never wrap or jiggle.
        let widest: String = media::fmt_duration(hi).chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        let time_width = Length::Fixed(textfit::width(&widest, 13.0).ceil() + 4.0);
        let time = |secs: f64, color| text(media::fmt_duration(secs)).size(13).color(color).wrapping(Wrapping::None).width(time_width);
        let mut bar = row![toggle, time(pos, TEXT).align_x(Alignment::End)].spacing(10).align_y(Alignment::Center);
        if hi > lo {
            bar = bar.push(
                iced::widget::slider(lo..=hi, pos.clamp(lo, hi), Message::SeekDrag)
                    .on_release(Message::SeekCommit)
                    .step(0.1)
                    .width(Length::Fixed(280.0))
                    .style(style::slider_style),
            );
        }
        bar = bar
            .push(time(hi, TEXT_DIM))
            .push(fitted_text(
                {
                    let mut label = file.name();
                    if let Some(title) = p.chapter.and_then(|i| self.chapters.chapter_title(p.id, i)) {
                        label = format!("{label} — {title}");
                    }
                    if p.paused { format!("Paused · {label}") } else { label }
                },
                if p.paused { style::WARN } else { TEXT_DIM },
                13.0,
                260.0,
            ));
        Some(mouse_area(bar).on_enter(Message::HoverTransport(true)).on_exit(Message::HoverTransport(false)).into())
    }

    /// Tabs whose table has the play/pause column.
    fn playable(&self) -> bool {
        matches!(self.tab, Tab::Merge | Tab::Convert | Tab::Chapters)
    }

    fn busy(&self) -> bool {
        self.merge.is_running() || self.convert.is_running() || self.meta.is_running() || self.chapters.is_running()
    }

    fn click(&mut self, id: u64) {
        let index_of = |id: u64| self.files.iter().position(|f| f.id == id);
        if self.modifiers.shift() {
            if let (Some(a), Some(b)) = (self.anchor.and_then(index_of), index_of(id)) {
                let (lo, hi) = (a.min(b), a.max(b));
                if !self.modifiers.command() {
                    self.selected.clear();
                }
                self.selected.extend(self.files[lo..=hi].iter().map(|f| f.id));
                return;
            }
        }
        if self.modifiers.command() {
            if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
        } else if self.selected.len() == 1 && self.selected.contains(&id) {
            // Clicking the only selected row again clears the selection.
            self.selected.clear();
        } else {
            self.selected.clear();
            self.selected.insert(id);
        }
        self.anchor = Some(id);
    }

    fn sort_files(&mut self, key: SortKey, ascending: bool) {
        let text_key = |f: &AudioFile| -> String {
            match key {
                SortKey::Name => f.path.to_string_lossy().into_owned(),
                SortKey::Title => f.book_title(),
                SortKey::Author => f.book_author(),
                SortKey::Asin => f.asin(),
                SortKey::Format => f.info().map(|p| p.codec.clone()).unwrap_or_default(),
                SortKey::Duration | SortKey::Bitrate => String::new(),
            }
        };
        self.files.sort_by(|a, b| {
            let ord = if key == SortKey::Duration {
                a.duration().total_cmp(&b.duration())
            } else if key == SortKey::Bitrate {
                a.bitrate().unwrap_or(0).cmp(&b.bitrate().unwrap_or(0))
            } else {
                media::natural_cmp(&text_key(a), &text_key(b))
            };
            if ascending { ord } else { ord.reverse() }
        });
    }

    fn move_selected(&mut self, up: bool) {
        if self.selected.is_empty() {
            return;
        }
        let n = self.files.len();
        let order: Vec<usize> = if up { (0..n).collect() } else { (0..n).rev().collect() };
        for i in order {
            if !self.selected.contains(&self.files[i].id) {
                continue;
            }
            let j = if up { i.checked_sub(1) } else { (i + 1 < n).then_some(i + 1) };
            if let Some(j) = j {
                if !self.selected.contains(&self.files[j].id) {
                    self.files.swap(i, j);
                }
            }
        }
        self.sort = None;
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        let existing: HashSet<PathBuf> = self.files.iter().map(|f| f.path.clone()).collect();
        let mut seen = HashSet::new();
        let mut jobs = Vec::new();
        for path in paths {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            if !path.is_file() || existing.contains(&path) || !seen.insert(path.clone()) {
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            jobs.push((id, path.clone()));
            self.files.push(AudioFile { id, path, probe: None, generation: 0 });
        }
        probe_task(jobs)
    }

    // -- View ---------------------------------------------------------------

    fn view(&self) -> Element<'_, Message> {
        let spec = match self.tab {
            Tab::Rename => self.rename.table(&self.files, &self.selected),
            Tab::Metadata => self.meta.table(&self.files, &self.selected),
            Tab::Chapters => self.chapters.table(&self.files),
            Tab::Merge => self.merge.table(&self.files, &self.selected),
            Tab::Convert => self.convert.table(&self.files, &self.selected),
        };

        let any = !self.files.is_empty();
        let busy = self.busy();
        let file_buttons: Element<'_, Message> = if self.tab == Tab::Chapters {
            self.chapters.buttons(&self.files, self.player_bar())
        } else {
            row![
            text(if self.files.is_empty() {
                String::new()
            } else {
                format!(
                    "{} files · {} selected · {} total",
                    self.files.len(),
                    self.selected.len(),
                    media::fmt_duration(self.files.iter().map(|f| f.duration()).sum())
                )
            })
            .size(12)
            .color(TEXT_DIM),
            horizontal_space(),
            // Transport bar (only while playing on a playback tab), left of the small buttons.
            self.player_bar().filter(|_| self.playable()).map_or_else(
                || Element::from(Space::with_width(0)),
                |p| row![p, Space::with_width(12)].align_y(Alignment::Center).into()
            ),
            style::icon_button(Icon::FolderPlus, Some(Message::AddFolder)),
            style::icon_button(Icon::Plus, Some(Message::AddFiles)),
            style::icon_button(
                Icon::Minus,
                (!self.selected.is_empty() && !busy).then_some(Message::RemoveSelected)
            ),
            style::icon_button(Icon::Clear, (any && !busy).then_some(Message::ClearAll)),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
        };

        let tabs = Row::with_children(Tab::ALL.iter().map(|&t| {
            button(text(t.label()).size(14))
                .padding([7, 12])
                .style(style::tab_style(t == self.tab))
                .on_press(Message::TabSelected(t))
                .into()
        }))
        .spacing(10);

        let content: Element<'_, Message> = match self.tab {
            Tab::Rename => self.rename.view(&self.files, &self.selected),
            Tab::Metadata => self.meta.view(&self.files, &self.selected),
            Tab::Chapters => self.chapters.view(&self.files),
            Tab::Merge => self.merge.view(&self.files, &self.selected),
            Tab::Convert => self.convert.view(&self.files, &self.selected),
        };

        let mut page = Column::new().spacing(10).padding(12);
        if let Some(Err(e)) = &self.tools {
            page = page.push(text(e.clone()).color(style::ERROR));
        }
        if let Some(e) = &self.play_error {
            page = page.push(text(format!("Playback: {e}")).color(style::ERROR));
        }
        page.push(self.file_table(spec))
            .push(column![file_buttons, tabs].spacing(4))
            .push(horizontal_rule(1).style(style::separator))
            .push(content)
            .into()
    }

    fn play_button<'a>(&self, key: PlayKey) -> Element<'a, Message> {
        let state = self.playing.as_ref().filter(|p| p.key() == key).map(|p| p.paused);
        let (icon, color, tip) = match state {
            Some(false) => (Icon::Pause, style::ACCENT, "Pause"),
            Some(true) => (Icon::Play, style::ACCENT, "Resume"),
            None => (Icon::Play, TEXT_DIM, "Play"),
        };
        let b = button(icon.view(14.0, color)).padding(5).style(style::flat_style).on_press(key.toggle_message());
        let tip = iced::widget::tooltip(
            b,
            container(text(tip).size(12)).padding([3, 8]).style(style::tooltip_box),
            iced::widget::tooltip::Position::Right,
        );
        container(
            mouse_area(tip)
                .on_enter(Message::HoverPlayButton(Some(key)))
                .on_exit(Message::HoverPlayButton(None)),
        )
        .center_x(Length::Fixed(PLAY_COLUMN))
        .into()
    }

    /// Portions of every column (Name first) on the current tab.
    fn column_portions(&self) -> Vec<u16> {
        let spec = match self.tab {
            Tab::Rename => self.rename.table(&self.files, &self.selected),
            Tab::Metadata => self.meta.table(&self.files, &self.selected),
            Tab::Chapters => self.chapters.table(&self.files),
            Tab::Merge => self.merge.table(&self.files, &self.selected),
            Tab::Convert => self.convert.table(&self.files, &self.selected),
        };
        if spec.rows.is_some() {
            return spec.columns.iter().map(|c| c.portion).collect();
        }
        std::iter::once(spec.name_portion).chain(spec.columns.iter().map(|c| c.portion)).collect()
    }

    /// Width available to cells (table interior minus the divider handles).
    fn cells_width(&self, columns: usize) -> f32 {
        // Page padding (12 each side) and the table frame (border + padding).
        let inner = self.window_width - 24.0 - 4.0 - if self.playable() { PLAY_COLUMN } else { 0.0 };
        (inner - HANDLE_WIDTH * columns.saturating_sub(1) as f32).max(200.0)
    }

    /// Pixel widths for all but the last column: the user's, or derived from the defaults.
    fn current_widths(&self) -> Vec<f32> {
        let portions = self.column_portions();
        let n = portions.len();
        if let Some(w) = self.col_widths.get(&self.tab).filter(|w| w.len() + 1 == n) {
            return w.clone();
        }
        let avail = self.cells_width(n);
        let total: f32 = portions.iter().map(|&p| p as f32).sum();
        portions[..n - 1].iter().map(|&p| avail * p as f32 / total).collect()
    }

    /// The user's widths for this tab, shrunk if the window got too small for them.
    fn effective_widths(&self, columns: usize) -> Option<Vec<f32>> {
        let w = self.col_widths.get(&self.tab).filter(|w| w.len() + 1 == columns)?;
        let room = self.cells_width(columns) - MIN_LAST_COLUMN;
        let sum: f32 = w.iter().sum();
        let scale = if sum > room && sum > 0.0 { room / sum } else { 1.0 };
        Some(w.iter().map(|x| x * scale).collect())
    }

    /// Approximate pixel width of every column, used to decide where text must be shortened.
    fn pixel_widths(&self, portions: &[u16]) -> Vec<f32> {
        let n = portions.len();
        let avail = self.cells_width(n);
        match self.effective_widths(n) {
            Some(mut w) => {
                let used: f32 = w.iter().sum();
                w.push((avail - used).max(MIN_LAST_COLUMN));
                w
            }
            None => {
                let total: f32 = portions.iter().map(|&p| p as f32).sum();
                portions.iter().map(|&p| avail * p as f32 / total).collect()
            }
        }
    }

    fn file_table<'a>(&'a self, mut spec: TableSpec<'a>) -> Element<'a, Message> {
        let custom = spec.rows.take();
        let mut columns = if custom.is_some() {
            Vec::new()
        } else {
            vec![Col { title: "Name", portion: spec.name_portion, sort: Some(SortKey::Name) }]
        };
        columns.extend(spec.columns.iter().copied());
        let last = columns.len() - 1;
        let widths = self.effective_widths(columns.len());
        let width_of = |i: usize| -> Length {
            match &widths {
                Some(w) if i < w.len() => Length::Fixed(w[i]),
                Some(_) => Length::Fill,
                None => Length::FillPortion(columns[i].portion),
            }
        };
        let dragging = self.col_drag.as_ref().map(|d| d.col);
        let portions: Vec<u16> = columns.iter().map(|c| c.portion).collect();
        let px = self.pixel_widths(&portions);

        let header = Row::with_children(columns.iter().enumerate().flat_map(|(i, c)| {
            let arrow: Element<'a, Message> = match (c.sort, self.sort) {
                (Some(k), Some((sk, asc))) if k == sk => {
                    (if asc { Icon::SortDown } else { Icon::SortUp }).view(14.0, TEXT).into()
                }
                (Some(_), _) => Icon::SortDown.view(14.0, TEXT_DIM).into(),
                (None, _) => Space::with_width(0).into(),
            };
            let cell = button(
                row![text(c.title).size(14).wrapping(Wrapping::None), horizontal_space(), arrow]
                    .align_y(Alignment::Center),
            )
            .padding([7, 7])
            .width(Length::Fill)
            .style(style::flat_style)
            .on_press_maybe(c.sort.map(Message::Sort));
            let mut items: Vec<Element<'a, Message>> = vec![container(cell).width(width_of(i)).clip(true).into()];
            if i < last {
                // Drag handle: drag to resize the column on its left, double-click to reset.
                let active = dragging == Some(i);
                let handle = container(
                    vertical_rule(if active { 2 } else { 1 })
                        .style(if active { style::separator_active } else { style::separator }),
                )
                .center_x(Length::Fixed(HANDLE_WIDTH))
                .height(Length::Fill);
                items.push(
                    mouse_area(handle)
                        .on_press(Message::ColumnDragStart(i))
                        .interaction(mouse::Interaction::ResizingHorizontally)
                        .into(),
                );
            }
            items
        }))
        .height(Length::Fixed(32.0));
        let header: Element<'a, Message> = if self.playable() {
            row![Space::with_width(PLAY_COLUMN), header].into()
        } else {
            header.into()
        };

        let body: Element<'a, Message> = if let Some((rows, empty)) = custom {
            if rows.is_empty() {
                container(text(empty).color(TEXT_DIM)).center(Length::Fill).into()
            } else {
                let rows = rows.into_iter().map(|row_spec| {
                    let mut r = Row::new().align_y(Alignment::Center);
                    if self.playable() {
                        r = r.push(match row_spec.play {
                            Some(key) => self.play_button(key),
                            None => Space::with_width(PLAY_COLUMN).into(),
                        });
                    }
                    for (i, cell) in row_spec.cells.into_iter().enumerate().take(columns.len()) {
                        let content: Element<'a, Message> = match cell {
                            Cell::Text { text, color, size } => fitted_text(text, color, size, px[i] - 14.0 - FIT_SLACK),
                            Cell::Widget(w) => w,
                        };
                        if i > 0 {
                            r = r.push(Space::with_width(HANDLE_WIDTH));
                        }
                        r = r.push(container(content).padding([0, 7]).width(width_of(i)).clip(true));
                    }
                    mouse_area(
                        container(r)
                            .center_y(Length::Fixed(ROW_HEIGHT))
                            .width(Length::Fill)
                            .style(style::row_style(row_spec.selected)),
                    )
                    .on_press(row_spec.on_press)
                    .into()
                });
                scrollable(Column::with_children(rows)).height(Length::Fill).style(style::scroll_style).into()
            }
        } else if self.files.is_empty() {
            container(
                column![
                    Icon::Audio.view(40.0, style::BORDER_STRONG),
                    text(if self.drag_hover {
                        "Release to add these files"
                    } else {
                        "Drop audio files or folders here, or use the + buttons below."
                    })
                    .color(if self.drag_hover { style::ACCENT } else { TEXT_DIM }),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .into()
        } else {
            let rows = self.files.iter().map(|f| {
                let selected = self.selected.contains(&f.id);
                let (icon_color, name_color) = match &f.probe {
                    Some(Err(_)) => (style::ERROR, style::ERROR),
                    None => (TEXT_DIM, TEXT),
                    Some(Ok(_)) => (style::ICON_GREEN, TEXT),
                };
                // Name cell: 6 px padding each side, 16 px icon, 6 px gap.
                let name = fitted_text(f.name(), name_color, 14.0, px[0] - 12.0 - 22.0 - FIT_SLACK);
                let mut r = Row::new().align_y(Alignment::Center);
                if self.playable() {
                    r = r.push(self.play_button(PlayKey::File(f.id)));
                }
                r = r.push(
                    container(row![Icon::Audio.view(16.0, icon_color), name].spacing(6).align_y(Alignment::Center))
                        .padding([0, 6])
                        .width(width_of(0))
                        .clip(true),
                );
                let cells = spec.cells.remove(&f.id).unwrap_or_default();
                for (i, cell) in cells.into_iter().enumerate().take(spec.columns.len()) {
                    let content: Element<'a, Message> = match cell {
                        Cell::Text { text, color, size } => {
                            fitted_text(text, color, size, px[i + 1] - 14.0 - FIT_SLACK)
                        }
                        Cell::Widget(w) => w,
                    };
                    r = r
                        .push(Space::with_width(HANDLE_WIDTH))
                        .push(container(content).padding([0, 7]).width(width_of(i + 1)).clip(true));
                }
                mouse_area(
                    container(r)
                        .center_y(Length::Fixed(ROW_HEIGHT))
                        .width(Length::Fill)
                        .style(style::row_style(selected)),
                )
                .on_press(Message::RowClicked(f.id))
                .into()
            });
            scrollable(Column::with_children(rows))
                .height(Length::Fill)
                .style(style::scroll_style)
                .into()
        };

        container(column![
            container(header).style(style::table_header),
            horizontal_rule(1).style(style::separator),
            body
        ])
        .style(if self.drag_hover { style::table_frame_drop } else { style::table_frame })
        .padding(1)
        .height(Length::Fill)
        .into()
    }
}

fn probe_task(jobs: Vec<(u64, PathBuf)>) -> Task<Message> {
    if jobs.is_empty() {
        return Task::none();
    }
    let s = stream::iter(jobs)
        .map(|(id, path)| async move { (id, media::probe(path).await) })
        .buffer_unordered(6);
    Task::run(s, |(id, r)| Message::Probed(id, r))
}

/// Shorthand used by the tab modules for plain text cells.
pub fn cell_text<'a>(s: impl Into<String>) -> Cell<'a> {
    Cell::colored(s, TEXT, 14.0)
}

/// Single-line text that is shortened with "…" when wider than `max` px,
/// with the full text in a tooltip.
fn fitted_text<'a>(s: String, color: iced::Color, size: f32, max: f32) -> Element<'a, Message> {
    match textfit::fit(&s, size, max.max(10.0)) {
        None => text(s).size(size).color(color).wrapping(Wrapping::None).into(),
        Some(short) => iced::widget::tooltip(
            text(short).size(size).color(color).wrapping(Wrapping::None),
            container(text(s).size(13).color(TEXT)).max_width(640.0).padding([5, 9]).style(style::tooltip_box),
            iced::widget::tooltip::Position::FollowCursor,
        )
        .into(),
    }
}

/// Width of the play/pause column on the Merge and Convert tabs.
const PLAY_COLUMN: f32 = 32.0;

/// The file being previewed. ffplay can't seek on command, so each seek
/// starts a new player "run" at the new position; the position shown is
/// kept by our own clock, which only counts time spent actually playing.
struct Playing {
    id: u64,
    /// Set when started from a chapter's play button.
    chapter: Option<usize>,
    /// Part of the file being played: the chapter's (start, end); unused for whole files.
    range: (f64, f64),
    duration: f64,
    /// Increments for every ffplay process started; stale events are ignored.
    run: u64,
    pid: Option<u32>,
    handle: Option<iced::task::Handle>,
    paused: bool,
    /// Position the current run started from.
    base: f64,
    /// Seconds played in the current run before the latest pause.
    played: f64,
    /// When the current stretch of playing started (None while paused or starting).
    since: Option<Instant>,
    /// Slider value while the user is dragging it.
    drag: Option<f64>,
}

impl Playing {
    fn new(id: u64, duration: f64) -> Self {
        Self { id, chapter: None, range: (0.0, duration), duration, run: 0, pid: None, handle: None, paused: false, base: 0.0, played: 0.0, since: None, drag: None }
    }

    fn key(&self) -> PlayKey {
        match self.chapter {
            Some(i) => PlayKey::Chapter(self.id, i),
            None => PlayKey::File(self.id),
        }
    }

    /// (start, end) the transport bar spans: the chapter, or the whole file.
    fn range(&self) -> (f64, f64) {
        if self.chapter.is_some() { self.range } else { (0.0, self.duration) }
    }

    fn position(&self) -> f64 {
        let running = self.since.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let pos = self.base + self.played + running;
        let end = self.range().1;
        if end > 0.0 { pos.min(end) } else { pos }
    }

    fn pause_clock(&mut self) {
        if let Some(t) = self.since.take() {
            self.played += t.elapsed().as_secs_f64();
        }
    }

    /// Stops the current ffplay process (dropping the task kills it, even when suspended).
    fn kill_run(&mut self) {
        self.pause_clock();
        if let Some(h) = self.handle.take() {
            h.abort();
        }
        self.pid = None;
    }
}

/// Fixed height of every table row.
const ROW_HEIGHT: f32 = 32.0;
/// Safety margin so measured text never touches the column edge.
const FIT_SLACK: f32 = 4.0;

const WINDOW_WIDTH: f32 = 1440.0;
const HANDLE_WIDTH: f32 = 9.0;
const MIN_COLUMN: f32 = 48.0;
const MIN_LAST_COLUMN: f32 = 80.0;

struct ColDrag {
    col: usize,
    /// Cursor x at the first move event after the press.
    start_x: Option<f32>,
    start_width: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(tab: Tab) -> App {
        let (mut app, _) = App::new();
        app.tab = tab;
        app
    }

    #[test]
    fn dragging_a_divider_resizes_that_column() {
        let mut a = app(Tab::Convert);
        let before = a.current_widths();
        assert_eq!(before.len(), 4, "convert has 5 columns, 4 resizable");
        let _ = a.update(Message::ColumnDragStart(1));
        let _ = a.update(Message::ColumnDragMove(500.0));
        let _ = a.update(Message::ColumnDragMove(560.0));
        let _ = a.update(Message::ColumnDragEnd);
        let after = a.current_widths();
        assert!((after[1] - before[1] - 60.0).abs() < 0.01, "{before:?} -> {after:?}");
        assert_eq!(after[0], before[0]);
        assert!(a.col_drag.is_none());
        // Other tabs keep their own layout.
        a.tab = Tab::Rename;
        assert!(a.col_widths.get(&Tab::Rename).is_none());
    }

    #[test]
    fn columns_respect_minimum_and_leave_room_for_the_last() {
        let mut a = app(Tab::Metadata);
        let _ = a.update(Message::ColumnDragStart(0));
        let _ = a.update(Message::ColumnDragMove(800.0));
        let _ = a.update(Message::ColumnDragMove(-5000.0));
        assert_eq!(a.current_widths()[0], MIN_COLUMN);
        let _ = a.update(Message::ColumnDragMove(50_000.0));
        let w = a.current_widths();
        let sum: f32 = w.iter().sum();
        assert!(sum <= a.cells_width(4) - MIN_LAST_COLUMN + 0.01, "{w:?}");
    }

    #[test]
    fn double_click_on_divider_resets_layout() {
        let mut a = app(Tab::Merge);
        let _ = a.update(Message::ColumnDragStart(2));
        let _ = a.update(Message::ColumnDragMove(10.0));
        let _ = a.update(Message::ColumnDragMove(90.0));
        let _ = a.update(Message::ColumnDragEnd);
        assert!(a.col_widths.contains_key(&Tab::Merge));
        let _ = a.update(Message::ColumnDragStart(2));
        assert!(!a.col_widths.contains_key(&Tab::Merge));
    }

    #[test]
    fn widths_shrink_with_the_window() {
        let mut a = app(Tab::Rename);
        let _ = a.update(Message::ColumnDragStart(0));
        let _ = a.update(Message::ColumnDragMove(0.0));
        let _ = a.update(Message::ColumnDragMove(400.0));
        let _ = a.update(Message::ColumnDragEnd);
        let _ = a.update(Message::WindowResized(700.0));
        let w = a.effective_widths(2).unwrap();
        assert!(w[0] <= a.cells_width(2) - MIN_LAST_COLUMN + 0.01, "{w:?}");
    }

    #[test]
    fn bitrate_formatting() {
        assert_eq!(media::fmt_bitrate(Some(127_999)), "128 kbps");
        assert_eq!(media::fmt_bitrate(None), "");
    }
}

#[cfg(test)]
mod player_tests {
    use super::*;

    #[test]
    fn clicking_other_controls_stops_playback() {
        let (mut a, _) = App::new();
        a.tab = Tab::Convert;
        for id in [1, 2] {
            a.files.push(AudioFile { id, path: format!("/tmp/{id}.mp3").into(), probe: None, generation: 0 });
        }
        let _ = a.update(Message::PlayToggle(1));

        // Pressing the playing row's own play/pause button is allowed.
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::File(1))));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_some());

        // So is anything on the transport bar.
        let _ = a.update(Message::HoverPlayButton(None));
        let _ = a.update(Message::HoverTransport(true));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_some());
        let _ = a.update(Message::HoverTransport(false));

        // Another row's play button stops it (its release then starts that row).
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::File(2))));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_none());
        let _ = a.update(Message::PlayToggle(2));
        assert!(a.playing.as_ref().is_some_and(|p| p.id == 2));

        // Any other button, tab, field or row stops it and hides the bar.
        let _ = a.update(Message::HoverPlayButton(None));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_none());
        assert!(a.player_bar().is_none());

        // The transport hover is forgotten when the bar goes away mid-hover.
        let _ = a.update(Message::PlayToggle(1));
        let _ = a.update(Message::HoverTransport(true));
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::File(1))));
        let _ = a.update(Message::WidgetPressed); // still exempt
        let _ = a.update(Message::HoverPlayButton(None));
        a.stop_playback();
        assert!(!a.hover_transport);
        let _ = a.update(Message::PlayToggle(2));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_none(), "stale transport hover must not exempt clicks");
    }

    #[test]
    fn chapter_play_buttons_start_at_the_chapter() {
        let (mut a, _) = App::new();
        a.tab = Tab::Chapters;
        let probe = Probe {
            duration: 60.0,
            chapter_list: vec![
                media::ProbeChapter { start: 0.0, end: 20.0, title: "Intro".into() },
                media::ProbeChapter { start: 20.0, end: 60.0, title: "Main".into() },
            ],
            ..Default::default()
        };
        a.files.push(AudioFile { id: 9, path: "/tmp/book.m4b".into(), probe: Some(Ok(probe)), generation: 1 });
        let _ = a.update(Message::PlayerTick); // let the chapters tab load the file

        let _ = a.update(Message::PlayChapter(1));
        let p = a.playing.as_ref().expect("playing");
        assert_eq!((p.id, p.chapter, p.base), (9, Some(1), 20.0));
        assert!(a.player_bar().is_some());
        // Plays only the chapter: the bar spans it and seeks stay inside it.
        assert_eq!(p.range(), (20.0, 60.0));
        let _ = a.update(Message::SeekDrag(5.0));
        let _ = a.update(Message::SeekCommit);
        assert_eq!(a.playing.as_ref().unwrap().base, 20.0, "seek before the chapter clamps to its start");
        // Back to a fresh start of the chapter for the rest of the test.
        let _ = a.update(Message::SeekDrag(20.0));
        let _ = a.update(Message::SeekCommit);

        // Its own button pauses/resumes (no process yet, so nothing is signalled).
        let _ = a.update(Message::PlayChapter(1));
        assert!(a.playing.as_ref().unwrap().paused);
        let _ = a.update(Message::PlayChapter(1));
        assert!(!a.playing.as_ref().unwrap().paused);

        // Click rule: the playing chapter's button is exempt…
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::Chapter(9, 1))));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_some());
        // …another chapter's button stops it, and its release starts that chapter.
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::Chapter(9, 0))));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_none());
        let _ = a.update(Message::PlayChapter(0));
        let p = a.playing.as_ref().unwrap();
        assert_eq!((p.chapter, p.base), (Some(0), 0.0));
        assert_eq!(p.range(), (0.0, 20.0));
        let _ = a.update(Message::SeekDrag(45.0));
        let _ = a.update(Message::SeekCommit);
        assert!((a.playing.as_ref().unwrap().base - 19.75).abs() < 1e-9, "seek past the chapter clamps near its end");
        // A file-level key for the same file isn't the chapter's key.
        let _ = a.update(Message::HoverPlayButton(Some(PlayKey::File(9))));
        let _ = a.update(Message::WidgetPressed);
        assert!(a.playing.is_none());
    }

    #[test]
    fn pause_by_stopping_the_player_resumes_at_the_same_spot() {
        // The Windows behaviour: pausing stops ffplay, resuming restarts it where it was.
        let (mut a, _) = App::new();
        a.suspend_player = false;
        a.tab = Tab::Convert;
        a.files.push(AudioFile { id: 4, path: "/tmp/w.mp3".into(), probe: None, generation: 0 });
        let _ = a.update(Message::PlayToggle(4));
        let run = {
            let p = a.playing.as_mut().unwrap();
            p.duration = 100.0;
            p.range = (0.0, 100.0);
            p.pid = Some(4_242_424); // never signalled on this path
            p.since = Some(Instant::now() - Duration::from_secs(5));
            p.run
        };
        let _ = a.update(Message::PlayToggle(4)); // pause
        let p = a.playing.as_ref().unwrap();
        assert!(p.paused && p.handle.is_none() && p.pid.is_none(), "player stopped, not suspended");
        let at = p.position();
        assert!((at - 5.0).abs() < 0.2, "{at}");
        let _ = a.update(Message::PlayToggle(4)); // resume
        let p = a.playing.as_ref().unwrap();
        assert!(!p.paused && p.handle.is_some() && p.run > run, "restarted as a new run");
        assert!((p.base - at).abs() < 1e-9, "resumes where it paused");
    }

    #[test]
    fn position_clock_and_seeking() {
        let (mut a, _) = App::new();
        a.tab = Tab::Merge;
        a.files.push(AudioFile { id: 3, path: "/tmp/y.mp3".into(), probe: None, generation: 0 });
        let _ = a.update(Message::PlayToggle(3));
        let first_run = a.playing.as_ref().unwrap().run;
        // Pretend the player started 2 s ago (no real process: pid stays a dummy we never signal).
        {
            let p = a.playing.as_mut().unwrap();
            p.duration = 60.0;
            p.since = Some(Instant::now() - Duration::from_secs(2));
        }
        let pos = a.playing.as_ref().unwrap().position();
        assert!((pos - 2.0).abs() < 0.2, "{pos}");

        // Pause freezes the clock.
        let _ = a.update(Message::PlayToggle(3));
        let p = a.playing.as_ref().unwrap();
        assert!(p.paused && p.since.is_none());
        let frozen = p.position();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(a.playing.as_ref().unwrap().position(), frozen);

        // Seek while paused: stays paused at the new spot, player process dropped.
        let _ = a.update(Message::SeekDrag(30.0));
        let _ = a.update(Message::SeekCommit);
        let p = a.playing.as_ref().unwrap();
        assert!(p.paused && p.handle.is_none());
        assert!((p.position() - 30.0).abs() < 0.01);

        // Resume starts a new run from 30 s.
        let _ = a.update(Message::PlayToggle(3));
        let p = a.playing.as_ref().unwrap();
        assert!(!p.paused && p.run > first_run && (p.base - 30.0).abs() < 0.01);

        // A late "finished" from the old run must not stop playback.
        let _ = a.update(Message::Player { id: 3, run: first_run, event: player::PlayerEvent::Finished(Ok(())) });
        assert!(a.playing.is_some());

        // Seeking while playing restarts at the new spot; past-the-end is clamped.
        let _ = a.update(Message::SeekDrag(999.0));
        let _ = a.update(Message::SeekCommit);
        let p = a.playing.as_ref().unwrap();
        assert!(p.base <= 60.0 && p.base > 59.0, "{}", p.base);
    }

    #[cfg(target_os = "linux")]
    fn proc_state(pid: u32) -> char {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|s| s.rsplit(')').next().and_then(|r| r.trim().chars().next()))
            .unwrap_or('?')
    }

    // Uses `sleep` and /proc to watch real process states: Linux only.
    #[cfg(target_os = "linux")]
    #[test]
    fn play_pause_resume_and_finish() {
        let (mut a, _) = App::new();
        a.tab = Tab::Convert;
        a.files.push(AudioFile { id: 7, path: "/tmp/x.mp3".into(), probe: None, generation: 0 });
        let _ = a.update(Message::PlayToggle(7));
        assert!(a.playing.as_ref().is_some_and(|p| p.id == 7 && !p.paused));

        // Stand in for ffplay with a harmless child process.
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let run = a.playing.as_ref().unwrap().run;
        let _ = a.update(Message::Player { id: 7, run, event: player::PlayerEvent::Started(child.id()) });
        let _ = a.update(Message::PlayToggle(7));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(a.playing.as_ref().unwrap().paused);
        assert_eq!(proc_state(child.id()), 'T', "paused = process stopped");
        let _ = a.update(Message::PlayToggle(7));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!a.playing.as_ref().unwrap().paused);
        assert_eq!(proc_state(child.id()), 'S', "resumed = process running/sleeping");
        child.kill().unwrap();
        let _ = child.wait();

        let _ = a.update(Message::Player { id: 7, run, event: player::PlayerEvent::Finished(Ok(())) });
        assert!(a.playing.is_none());

        // Removing the playing file stops playback.
        let _ = a.update(Message::PlayToggle(7));
        a.selected.insert(7);
        let _ = a.update(Message::RemoveSelected);
        assert!(a.playing.is_none());
    }
}

#[cfg(test)]
mod player_fuzz {
    use super::*;

    /// Tiny deterministic RNG (no extra crates).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// Random user actions and player events against a simulated ffplay.
    /// After every step: the transport bar / play state must match a live player.
    #[test]
    fn random_sequences_keep_player_state_consistent() {
        for seed in 0..400u64 {
            let mut rng = Lcg(seed * 7919 + 1);
            let (mut a, _) = App::new();
            a.tab = Tab::Merge;
            for id in 1..=3 {
                a.files.push(AudioFile { id, path: format!("/tmp/fuzz{id}.mp3").into(), probe: None, generation: 0 });
            }
            // Simulated ffplay: (file id, run, started?) for the current process, if any.
            let mut live: Option<(u64, u64, bool)> = None;
            let mut old_runs: Vec<(u64, u64)> = Vec::new();
            let mut log: Vec<String> = Vec::new();

            for step in 0..60 {
                let msg = match rng.below(13) {
                    0..=2 => Message::PlayToggle(1 + rng.below(3)),
                    3 => Message::RowClicked(1 + rng.below(3)),
                    4 => Message::SelectNone,
                    5 => Message::SelectAll,
                    6 => Message::SeekDrag(rng.below(120) as f64 / 2.0),
                    7 => Message::SeekCommit,
                    8 | 9 => match live {
                        Some((id, run, false)) => Message::Player { id, run, event: player::PlayerEvent::Started(4_000_000 + run as u32) },
                        Some((id, run, true)) => Message::Player {
                            id,
                            run,
                            event: player::PlayerEvent::Finished(if rng.below(4) == 0 { Err("boom".into()) } else { Ok(()) }),
                        },
                        None => Message::PlayerTick,
                    },
                    10 => match old_runs.get(rng.below(old_runs.len().max(1) as u64) as usize) {
                        Some(&(id, run)) => Message::Player { id, run, event: player::PlayerEvent::Finished(Ok(())) },
                        None => Message::PlayerTick,
                    },
                    11 => Message::TabSelected(if rng.below(2) == 0 { Tab::Convert } else { Tab::Rename }),
                    _ => Message::Probed(1 + rng.below(3), Ok(Probe { duration: 30.0, ..Default::default() })),
                };
                log.push(format!("{msg:?}"));
                // Never signal real processes from a test: fake pids are only stored, and
                // pause/resume of a fake pid would hit set_paused, so skip toggles once started.
                let toggles_started = matches!(msg, Message::PlayToggle(id) if a.playing.as_ref().is_some_and(|p| p.id == id && p.pid.is_some()));
                if toggles_started {
                    // Equivalent state change without sending signals.
                    let p = a.playing.as_mut().unwrap();
                    if p.paused { p.paused = false; p.since = Some(Instant::now()); } else { p.pause_clock(); p.paused = true; }
                } else {
                    let _ = a.update(msg.clone());
                }

                // Update the simulated process from the app's state.
                match (&a.playing, live) {
                    (Some(p), Some((id, run, started))) if p.handle.is_some() && p.id == id && p.run == run => {
                        live = Some((id, run, started || p.pid.is_some()));
                    }
                    (Some(p), _) if p.handle.is_some() => {
                        if let Some((id, run, _)) = live { old_runs.push((id, run)); }
                        live = Some((p.id, p.run, p.pid.is_some()));
                    }
                    (_, Some((id, run, _))) => { old_runs.push((id, run)); live = None; }
                    _ => {}
                }
                if let (Message::Player { event: player::PlayerEvent::Finished(_), id, run }, Some((lid, lrun, _))) = (&msg, live) {
                    if *id == lid && *run == lrun { live = None; }
                }

                let ctx = || format!("seed {seed} step {step}\n{}", log.join("\n"));
                if let Some(p) = &a.playing {
                    assert!(p.paused || p.handle.is_some(), "shows playing without a player process\n{}", ctx());
                    assert!(p.pid.is_none() || p.handle.is_some(), "pid without a task\n{}", ctx());
                    assert!(!(p.pid.is_some() && !p.paused && p.since.is_none()), "playing but clock stopped\n{}", ctx());
                    assert!(a.files.iter().any(|f| f.id == p.id), "playing a removed file\n{}", ctx());
                    assert!(p.position() >= 0.0, "{}", ctx());
                } else {
                    assert!(a.player_bar().is_none(), "bar without playback\n{}", ctx());
                    assert!(live.is_none(), "orphaned player process\n{}", ctx());
                }
            }
        }
    }
}
