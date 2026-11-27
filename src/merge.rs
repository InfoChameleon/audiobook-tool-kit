//! Merge tab: join the target files (in list order) into one chapterized M4B.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;

use iced::task::Handle;
use iced::widget::{column, container, horizontal_space, progress_bar, row, text, text_input, Column};
use iced::{Alignment, Element, Length, Task};

use crate::audnex::{self, Book, Region};
use crate::media::{self, Bitrate, Channels, Chapter, JobEvent, MergeJob, SampleRate};
use crate::style::{self, Icon, ERROR, TEXT};
use crate::{cell_text, AudioFile, Cell, Col, Message, SortKey, TableSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChapterNaming {
    #[default]
    TitleTag,
    Filename,
    Numbered,
}

impl ChapterNaming {
    const ALL: &'static [ChapterNaming] = &[ChapterNaming::TitleTag, ChapterNaming::Filename, ChapterNaming::Numbered];
}

impl fmt::Display for ChapterNaming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ChapterNaming::TitleTag => "From title tags",
            ChapterNaming::Filename => "From filenames",
            ChapterNaming::Numbered => "Chapter 1, 2, 3…",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoverMode {
    #[default]
    FromFiles,
    Image,
    NoCover,
}

impl CoverMode {
    const ALL: &'static [CoverMode] = &[CoverMode::FromFiles, CoverMode::Image, CoverMode::NoCover];
}

impl fmt::Display for CoverMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CoverMode::FromFiles => "Embedded in files",
            CoverMode::Image => "Image file",
            CoverMode::NoCover => "No cover",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Text {
    Title,
    Authors,
    Narrators,
    Series,
    Genres,
    Year,
    Asin,
    Description,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Edit(Text, String),
    LookupAsin(String),
    Region(Region),
    Search,
    LookupDone(Result<Book, String>),
    CoverDone(Result<PathBuf, String>),
    Bitrate(Bitrate),
    Channels(Channels),
    SampleRate(SampleRate),
    Naming(ChapterNaming),
    ChapterTitle(u64, String),
    CoverMode(CoverMode),
    PickCover,
    CoverPicked(Option<PathBuf>),
    PickOutput,
    OutputPicked(Option<PathBuf>),
    Clear,
    Start,
    Cancel,
    Event(JobEvent),
}

fn m(msg: Msg) -> Message {
    Message::Merge(msg)
}

struct Running {
    handle: Handle,
    meta_file: PathBuf,
    output: PathBuf,
    custom_tags: Vec<(String, String)>,
    cover: Option<Vec<u8>>,
}

pub struct MergeState {
    texts: HashMap<Text, String>,
    extra: Vec<(String, String)>,
    lookup_asin: String,
    region: Region,
    looking_up: bool,
    bitrate: Bitrate,
    channels: Channels,
    sample_rate: SampleRate,
    naming: ChapterNaming,
    overrides: HashMap<u64, String>,
    cover_mode: CoverMode,
    cover_path: Option<PathBuf>,
    output: Option<PathBuf>,
    running: Option<Running>,
    progress: f32,
    status: Option<Result<String, String>>,
}

impl Default for MergeState {
    fn default() -> Self {
        let mut texts = HashMap::new();
        texts.insert(Text::Genres, "Audiobook".to_string());
        Self {
            texts,
            extra: Vec::new(),
            lookup_asin: String::new(),
            region: Region::ALL[0],
            looking_up: false,
            bitrate: Bitrate(64),
            channels: Channels::Auto,
            sample_rate: SampleRate::Auto,
            naming: ChapterNaming::default(),
            overrides: HashMap::new(),
            cover_mode: CoverMode::default(),
            cover_path: None,
            output: None,
            running: None,
            progress: 0.0,
            status: None,
        }
    }
}

impl MergeState {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn text(&self, t: Text) -> &str {
        self.texts.get(&t).map(String::as_str).unwrap_or("")
    }

    fn chapter_title(&self, f: &AudioFile, index: usize) -> String {
        if let Some(t) = self.overrides.get(&f.id) {
            return t.clone();
        }
        match self.naming {
            ChapterNaming::TitleTag => {
                let t = f.tag(&["title"]);
                if t.is_empty() { f.stem() } else { t }
            }
            ChapterNaming::Filename => f.stem(),
            ChapterNaming::Numbered => format!("Chapter {}", index + 1),
        }
    }

    fn chapters(&self, inputs: &[&AudioFile]) -> Vec<Chapter> {
        let mut start = 0u64;
        inputs
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let len = (f.duration() * 1000.0).round() as u64;
                let c = Chapter { title: self.chapter_title(f, i), start_ms: start, end_ms: start + len };
                start += len;
                c
            })
            .collect()
    }

    fn tags(&self) -> Vec<(String, String)> {
        let t = |x| self.text(x).trim().to_string();
        let mut v: Vec<(String, String)> = vec![
            ("title".into(), t(Text::Title)),
            ("album".into(), t(Text::Title)),
            ("artist".into(), t(Text::Authors)),
            ("album_artist".into(), t(Text::Authors)),
            ("composer".into(), t(Text::Narrators)),
            ("series".into(), t(Text::Series)),
            ("genre".into(), t(Text::Genres)),
            ("date".into(), t(Text::Year)),
            ("asin".into(), t(Text::Asin)),
            ("description".into(), t(Text::Description)),
            ("synopsis".into(), t(Text::Description)),
        ];
        v.extend(self.extra.iter().cloned());
        v.retain(|(_, val)| !val.is_empty());
        v
    }

    fn validate(&self, inputs: &[&AudioFile]) -> Result<PathBuf, String> {
        if inputs.is_empty() {
            return Err("Add files to merge.".into());
        }
        if let Some(f) = inputs.iter().find(|f| f.info().map(|p| p.duration <= 0.0).unwrap_or(true)) {
            return Err(format!("{} could not be read (unknown duration).", f.name()));
        }
        let Some(out) = self.output.clone() else {
            return Err("Choose an output file.".into());
        };
        if inputs.iter().any(|f| f.path == out) {
            return Err("The output file can't be one of the inputs.".into());
        }
        if self.cover_mode == CoverMode::Image && self.cover_path.is_none() {
            return Err("Choose a cover image, or change the cover option.".into());
        }
        Ok(out)
    }

    pub fn update(&mut self, msg: Msg, files: &[AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        match msg {
            Msg::Edit(t, v) => {
                self.texts.insert(t, v);
            }
            Msg::LookupAsin(s) => self.lookup_asin = s.trim().to_ascii_uppercase(),
            Msg::Region(r) => self.region = r,
            Msg::Search => {
                if self.lookup_asin.is_empty() || self.looking_up {
                    return Task::none();
                }
                self.looking_up = true;
                self.status = Some(Ok(format!("Looking up {} on audnex.us…", self.lookup_asin)));
                return Task::perform(audnex::fetch_book(self.lookup_asin.clone(), self.region), |r| {
                    m(Msg::LookupDone(r))
                });
            }
            Msg::LookupDone(result) => {
                self.looking_up = false;
                match result {
                    Err(e) => self.status = Some(Err(e)),
                    Ok(b) => {
                        for (t, v) in [
                            (Text::Title, &b.title),
                            (Text::Authors, &b.authors),
                            (Text::Narrators, &b.narrators),
                            (Text::Series, &b.series),
                            (Text::Genres, &b.genres),
                            (Text::Year, &b.year),
                            (Text::Asin, &b.asin),
                            (Text::Description, &b.description),
                        ] {
                            self.texts.insert(t, v.clone());
                        }
                        self.extra.clear();
                        for (k, v) in [("subtitle", &b.subtitle), ("series-part", &b.series_part), ("publisher", &b.publisher), ("language", &b.language)] {
                            if !v.is_empty() {
                                self.extra.push((k.to_string(), v.clone()));
                            }
                        }
                        self.status = Some(Ok(format!("Loaded “{}”.", b.title)));
                        if let Some(url) = b.image {
                            return Task::perform(audnex::fetch_cover(url), |r| m(Msg::CoverDone(r)));
                        }
                    }
                }
            }
            Msg::CoverDone(result) => match result {
                Ok(p) => {
                    self.cover_path = Some(p);
                    self.cover_mode = CoverMode::Image;
                    self.status = Some(Ok("Book details and cover loaded from audnex.us.".into()));
                }
                Err(e) => self.status = Some(Err(format!("Cover download failed: {e}"))),
            },
            Msg::Bitrate(b) => self.bitrate = b,
            Msg::Channels(c) => self.channels = c,
            Msg::SampleRate(s) => self.sample_rate = s,
            Msg::Naming(n) => {
                self.naming = n;
                self.overrides.clear();
            }
            Msg::ChapterTitle(id, t) => {
                self.overrides.insert(id, t);
            }
            Msg::CoverMode(c) => self.cover_mode = c,
            Msg::PickCover => return Task::perform(crate::pick_image(), |p| m(Msg::CoverPicked(p))),
            Msg::CoverPicked(p) => {
                if p.is_some() {
                    self.cover_path = p;
                    self.cover_mode = CoverMode::Image;
                }
            }
            Msg::PickOutput => {
                let title = self.text(Text::Title).trim();
                let name = if title.is_empty() { "Audiobook.m4b".to_string() } else { format!("{}.m4b", sanitize(title)) };
                return Task::perform(crate::pick_save_m4b(name), |p| m(Msg::OutputPicked(p)));
            }
            Msg::OutputPicked(p) => {
                if p.is_some() {
                    self.output = p;
                }
            }
            Msg::Clear => {
                let keep_output = self.output.take();
                *self = Self { output: keep_output, ..Self::default() };
            }
            Msg::Start => return self.start(files, selected),
            Msg::Cancel => {
                if let Some(r) = self.running.take() {
                    r.handle.abort();
                    let _ = std::fs::remove_file(&r.meta_file);
                    let _ = std::fs::remove_file(&r.output);
                    self.status = Some(Err("Cancelled.".into()));
                }
            }
            Msg::Event(JobEvent::Progress(p)) => self.progress = p,
            Msg::Event(JobEvent::Finished(result)) => {
                if let Some(r) = self.running.take() {
                    let _ = std::fs::remove_file(&r.meta_file);
                    let result = result.and_then(|()| media::write_mp4_tags(&r.output, &r.custom_tags, r.cover.as_deref()));
                    self.status = Some(match result {
                        Ok(()) => Ok(format!("Created {}", r.output.display())),
                        Err(e) => {
                            let _ = std::fs::remove_file(&r.output);
                            Err(e)
                        }
                    });
                }
            }
        }
        Task::none()
    }

    fn start(&mut self, files: &[AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        if self.running.is_some() {
            return Task::none();
        }
        let inputs = crate::targets(files, selected);
        let output = match self.validate(&inputs) {
            Ok(o) => o,
            Err(e) => {
                self.status = Some(Err(e));
                return Task::none();
            }
        };
        let channels = match self.channels {
            Channels::Mono => 1,
            Channels::Stereo => 2,
            Channels::Auto => {
                if inputs.iter().any(|f| f.info().and_then(|p| p.channels).unwrap_or(1) >= 2) { 2 } else { 1 }
            }
        };
        let sample_rate = match self.sample_rate {
            SampleRate::Hz(hz) => hz,
            SampleRate::Auto => inputs
                .iter()
                .filter_map(|f| f.info().and_then(|p| p.sample_rate))
                .max()
                .unwrap_or(44100)
                .min(48000),
        };
        // The cover is written with lofty after the merge (see media::write_mp4_tags).
        let cover: Option<Vec<u8>> = match self.cover_mode {
            CoverMode::NoCover => None,
            CoverMode::Image => match self.cover_path.as_ref().map(std::fs::read) {
                Some(Ok(bytes)) => Some(bytes),
                Some(Err(e)) => {
                    self.status = Some(Err(format!("Could not read the cover image: {e}")));
                    return Task::none();
                }
                None => None,
            },
            CoverMode::FromFiles => inputs
                .iter()
                .find_map(|f| f.info().and_then(|p| p.cover_stream).and_then(|s| media::extract_cover_blocking(&f.path, s))),
        };

        let meta_file = media::temp_path("chapters.txt");
        let chapters = self.chapters(&inputs);
        let total_secs = chapters.last().map(|c| c.end_ms as f64 / 1000.0).unwrap_or(0.0);
        let tags = self.tags();
        let custom_tags: Vec<(String, String)> =
            tags.iter().filter(|(k, _)| !media::is_mp4_native(k)).cloned().collect();
        let job = MergeJob {
            inputs: inputs.iter().map(|f| f.path.as_path()).collect(),
            chapters,
            tags,
            output: &output,
            metadata_file: &meta_file,
            bitrate: self.bitrate,
            channels,
            sample_rate,
        };
        let args = match media::merge_args(&job) {
            Ok(a) => a,
            Err(e) => {
                self.status = Some(Err(format!("Could not write chapter file: {e}")));
                return Task::none();
            }
        };
        let (task, handle) = Task::run(media::run_ffmpeg(args, total_secs), |e| m(Msg::Event(e))).abortable();
        self.running = Some(Running { handle, meta_file, output, custom_tags, cover });
        self.progress = 0.0;
        self.status = None;
        task
    }

    // -- View ---------------------------------------------------------------

    pub fn table<'a>(&'a self, files: &'a [AudioFile], selected: &HashSet<u64>) -> TableSpec<'a> {
        let inputs = crate::targets(files, selected);
        let chapters = self.chapters(&inputs);
        let busy = self.is_running();
        let mut cells: HashMap<u64, Vec<Cell<'a>>> = HashMap::new();
        for (f, c) in inputs.iter().zip(chapters) {
            let id = f.id;
            let title: Element<'a, Message> = text_input("Chapter title", &c.title)
                .size(14)
                .padding([2, 6])
                .style(style::input_cell)
                .on_input_maybe((!busy).then_some(move |t| m(Msg::ChapterTitle(id, t))))
                .into();
            cells.insert(
                id,
                vec![
                    Cell::Widget(title),
                    cell_text(media::fmt_duration(c.start_ms as f64 / 1000.0)),
                    cell_text(media::fmt_duration(f.duration())),
                    cell_text(media::fmt_bitrate(f.bitrate())),
                ],
            );
        }
        TableSpec {
            name_portion: 34,
            columns: vec![
                Col { title: "Chapter title", portion: 36, sort: None },
                Col { title: "Start", portion: 10, sort: None },
                Col { title: "Duration", portion: 10, sort: Some(SortKey::Duration) },
                Col { title: "Bitrate", portion: 10, sort: Some(SortKey::Bitrate) },
            ],
            cells,
            rows: None,
        }
    }

    pub fn view<'a>(
        &'a self,
        files: &'a [AudioFile],
        selected: &HashSet<u64>,
    ) -> Element<'a, Message> {
        let busy = self.is_running();
        let inputs = crate::targets(files, selected);
        let total: f64 = inputs.iter().map(|f| f.duration()).sum();
        const LW: f32 = 92.0;

        let top = row![
            style::dim(format!(
                "Merging: {} · {} · chapter order follows the list",
                crate::target_label(files, selected),
                media::fmt_duration(total)
            )),
            style::icon_button(Icon::Up, (!selected.is_empty() && !busy).then_some(Message::MoveSelected { up: true })),
            style::icon_button(Icon::Down, (!selected.is_empty() && !busy).then_some(Message::MoveSelected { up: false })),
            horizontal_space(),
            style::pick(Region::ALL, Some(self.region), |r| m(Msg::Region(r))).width(Length::Fixed(72.0)),
            style::input("Enter ASIN for Lookup", &self.lookup_asin, Some(|s| m(Msg::LookupAsin(s))))
                .on_submit(m(Msg::Search))
                .width(Length::Fixed(170.0)),
            style::push_button(
                if self.looking_up { "Searching…" } else { "Search" },
                (!self.lookup_asin.is_empty() && !self.looking_up).then_some(m(Msg::Search))
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let field = |label: &'a str, t: Text, ph: &'a str| {
            style::form_row(label, LW, style::input(ph, self.text(t), (!busy).then_some(move |s| m(Msg::Edit(t, s)))))
        };
        let col1 = column![
            field("Title:", Text::Title, "Book title"),
            field("Authors:", Text::Authors, "Authors"),
            field("Narrators:", Text::Narrators, "Narrators"),
            field("Series:", Text::Series, "Series"),
        ]
        .spacing(12)
        .width(Length::FillPortion(1));
        let col2 = column![
            field("Genres:", Text::Genres, "Genres"),
            field("Publish Year:", Text::Year, "Year"),
            field("ASIN:", Text::Asin, "Amazon ASIN ID"),
            field("Description:", Text::Description, "Description"),
        ]
        .spacing(12)
        .width(Length::FillPortion(1));

        let output_text = self.output.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let cover_text = match (self.cover_mode, &self.cover_path) {
            (CoverMode::Image, Some(p)) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            _ => String::new(),
        };
        let col3 = column![
            style::form_row(
                "Audio:",
                LW,
                row![
                    style::pick(Bitrate::ALL, Some(self.bitrate), |b| m(Msg::Bitrate(b))).width(Length::FillPortion(1)),
                    style::pick(Channels::ALL, Some(self.channels), |c| m(Msg::Channels(c))).width(Length::FillPortion(1)),
                    style::pick(SampleRate::ALL, Some(self.sample_rate), |s| m(Msg::SampleRate(s))).width(Length::FillPortion(1)),
                ]
                .spacing(8)
            ),
            style::form_row(
                "Chapters:",
                LW,
                style::pick(ChapterNaming::ALL, Some(self.naming), |n| m(Msg::Naming(n))).width(Length::Fill)
            ),
            style::form_row(
                "Cover:",
                LW,
                row![
                    style::pick(CoverMode::ALL, Some(self.cover_mode), |c| m(Msg::CoverMode(c))).width(Length::Fixed(170.0)),
                    style::dim(cover_text).width(Length::Fill),
                    style::push_button("Browse…", (!busy).then_some(m(Msg::PickCover))),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            ),
            style::form_row(
                "Output:",
                LW,
                row![
                    style::input("Choose where to save the .m4b", &output_text, None::<fn(String) -> Message>),
                    style::push_button("Browse…", (!busy).then_some(m(Msg::PickOutput))),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            ),
        ]
        .spacing(12)
        .width(Length::FillPortion(1));

        let form = row![col1, col2, col3]
            .spacing(28)
            .padding(iced::Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 0.0 });

        let status: Element<'a, Message> = match &self.status {
            Some(Ok(s)) => text(s.clone()).size(13).color(style::OK).into(),
            Some(Err(s)) => text(s.clone()).size(13).color(ERROR).into(),
            None => text("").into(),
        };
        let mut bar = row![container(status).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        if busy {
            bar = bar
                .push(progress_bar(0.0..=1.0, self.progress).height(10).width(Length::Fixed(260.0)).style(style::progress_style))
                .push(text(format!("{:.0}%", self.progress * 100.0)).size(13).color(TEXT).width(Length::Fixed(40.0)))
                .push(style::push_button("Cancel", Some(m(Msg::Cancel))));
        } else {
            bar = bar
                .push(style::push_button("Clear", Some(m(Msg::Clear))))
                .push(style::push_button("Create M4B", (!inputs.is_empty()).then_some(m(Msg::Start))));
        }

        Column::new()
            .push(top)
            .push(form)
            .push(container(bar).padding(iced::Padding { top: 6.0, ..iced::Padding::ZERO }))
            .spacing(16)
            .into()
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect()
}
