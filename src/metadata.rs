//! Metadata tab: view/edit book metadata for the selected files (or all files),
//! look a book up on audnex.us by ASIN, and lock fields against modification.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;

use iced::widget::{button, column, container, horizontal_space, row, text, text_editor, Column};
use iced::{Alignment, Element, Length, Task};

use crate::audnex::{self, Book, Region};
use crate::media;
use crate::style::{self, Icon, ACCENT, ERROR, TEXT, TEXT_DIM};
use crate::{cell_text, AudioFile, Col, Message, SortKey, TableSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Title,
    Subtitle,
    Authors,
    Narrators,
    Series,
    Genres,
    Year,
    Asin,
    Description,
}

impl Field {
    const LINE: [Field; 8] = [
        Field::Title,
        Field::Subtitle,
        Field::Authors,
        Field::Narrators,
        Field::Series,
        Field::Genres,
        Field::Year,
        Field::Asin,
    ];

    fn label(self) -> &'static str {
        match self {
            Field::Title => "Title:",
            Field::Subtitle => "Subtitle:",
            Field::Authors => "Authors:",
            Field::Narrators => "Narrators:",
            Field::Series => "Series:",
            Field::Genres => "Genres:",
            Field::Year => "Publish Year:",
            Field::Asin => "ASIN:",
            Field::Description => "Description:",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Field::Title => "Book title",
            Field::Subtitle => "Book subtitle",
            Field::Authors => "Authors",
            Field::Narrators => "Narrators",
            Field::Series => "Series",
            Field::Genres => "Genres",
            Field::Year => "Year",
            Field::Asin => "Amazon ASIN ID",
            Field::Description => "",
        }
    }

    /// Tags read for this field, in priority order.
    fn read_keys(self) -> &'static [&'static str] {
        match self {
            Field::Title => &["album", "title"],
            Field::Subtitle => &["subtitle"],
            Field::Authors => &["artist", "album_artist"],
            Field::Narrators => &["composer", "narrator"],
            Field::Series => &["series", "mvnm"],
            Field::Genres => &["genre"],
            Field::Year => &["date", "year"],
            Field::Asin => &["asin", "audible_asin"],
            Field::Description => &["description", "synopsis", "comment"],
        }
    }

    /// Tags written for this field.
    fn write_keys(self, single_file: bool, mp4: bool) -> Vec<&'static str> {
        match self {
            // For a single file the book title is also its title; for a
            // multi-file book, per-file titles are chapter names and are kept.
            Field::Title if single_file => vec!["album", "title"],
            Field::Title => vec!["album"],
            Field::Subtitle => vec!["subtitle"],
            Field::Authors => vec!["artist", "album_artist"],
            Field::Narrators => vec!["composer"],
            Field::Series => vec!["series"],
            Field::Genres => vec!["genre"],
            Field::Year => vec!["date"],
            Field::Asin => vec!["asin"],
            Field::Description if mp4 => vec!["description", "synopsis"],
            Field::Description => vec!["description"],
        }
    }

    fn value_of(self, f: &AudioFile) -> String {
        f.tag(self.read_keys())
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Edit(Field, String),
    Description(text_editor::Action),
    ToggleLock(Field),
    LookupAsin(String),
    Region(Region),
    Search,
    LookupDone(Result<Book, String>),
    CoverDone(Result<PathBuf, String>),
    PickCover,
    CoverPicked(Option<PathBuf>),
    EmbedCover(bool),
    Clear,
    Save,
    ConfirmSave,
    CancelSave,
    JobDone(u64, Result<(), String>),
}

fn m(msg: Msg) -> Message {
    Message::Meta(msg)
}

type Job = (u64, Vec<(String, String)>, Option<PathBuf>);

pub struct MetadataState {
    values: BTreeMap<Field, String>,
    description: text_editor::Content,
    dirty: HashSet<Field>,
    mixed: HashSet<Field>,
    locked: HashSet<Field>,
    loaded: Vec<(u64, u64)>,

    lookup_asin: String,
    region: Region,
    looking_up: bool,
    /// Extra tags from the last lookup (series-part, publisher, language).
    extra: Vec<(String, String)>,
    cover: Option<PathBuf>,
    embed_cover: bool,

    confirm: bool,
    queue: VecDeque<Job>,
    running: Option<u64>,
    total: usize,
    done: usize,
    errors: Vec<String>,
    status: Option<Result<String, String>>,
}

impl Default for MetadataState {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            description: text_editor::Content::new(),
            dirty: HashSet::new(),
            mixed: HashSet::new(),
            locked: HashSet::new(),
            loaded: Vec::new(),
            lookup_asin: String::new(),
            region: Region::ALL[0],
            looking_up: false,
            extra: Vec::new(),
            cover: None,
            embed_cover: false,
            confirm: false,
            queue: VecDeque::new(),
            running: None,
            total: 0,
            done: 0,
            errors: Vec::new(),
            status: None,
        }
    }
}

impl MetadataState {
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Reloads non-edited fields whenever the target files (or their tags) change.
    pub fn sync(&mut self, files: &[AudioFile], selected: &HashSet<u64>) {
        let targets = crate::targets(files, selected);
        let sig: Vec<(u64, u64)> = targets.iter().map(|f| (f.id, f.generation)).collect();
        if sig == self.loaded {
            return;
        }
        self.loaded = sig;
        self.confirm = false;
        for field in Field::LINE.into_iter().chain([Field::Description]) {
            if self.dirty.contains(&field) {
                continue;
            }
            let mut values = targets.iter().map(|f| field.value_of(f));
            let first = values.next().unwrap_or_default();
            let same = values.all(|v| v == first);
            let value = if same { first } else { String::new() };
            if same {
                self.mixed.remove(&field);
            } else {
                self.mixed.insert(field);
            }
            if field == Field::Description {
                self.description = text_editor::Content::with_text(&value);
            } else {
                self.values.insert(field, value);
            }
        }
    }

    fn value(&self, field: Field) -> String {
        if field == Field::Description {
            self.description.text().trim_end().to_string()
        } else {
            self.values.get(&field).cloned().unwrap_or_default()
        }
    }

    fn set(&mut self, field: Field, value: String) {
        if self.locked.contains(&field) {
            return;
        }
        if field == Field::Description {
            self.description = text_editor::Content::with_text(&value);
        } else {
            self.values.insert(field, value);
        }
        self.dirty.insert(field);
        self.mixed.remove(&field);
    }

    fn reset(&mut self) {
        self.dirty.clear();
        self.extra.clear();
        self.cover = None;
        self.embed_cover = false;
        self.loaded.clear();
        self.confirm = false;
    }

    fn pending_fields(&self) -> Vec<Field> {
        let mut v: Vec<Field> = self.dirty.iter().copied().filter(|f| !self.locked.contains(f)).collect();
        v.sort();
        v
    }

    fn has_changes(&self) -> bool {
        !self.pending_fields().is_empty() || (self.embed_cover && self.cover.is_some())
    }

    fn changes_for(&self, file: &AudioFile, single: bool) -> Vec<(String, String)> {
        let mp4 = media::is_mp4(&file.path);
        let mut out = Vec::new();
        for field in self.pending_fields() {
            let value = self.value(field);
            for key in field.write_keys(single, mp4) {
                out.push((key.to_string(), value.clone()));
            }
        }
        for (k, v) in &self.extra {
            let allowed = match k.as_str() {
                "series-part" => self.dirty.contains(&Field::Series) && !self.locked.contains(&Field::Series),
                _ => true,
            };
            if allowed {
                out.push((k.clone(), v.clone()));
            }
        }
        out
    }

    pub fn update(&mut self, msg: Msg, files: &[AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        match msg {
            Msg::Edit(field, value) => self.set(field, value),
            Msg::Description(action) => {
                if self.locked.contains(&Field::Description) {
                    return Task::none();
                }
                let edit = action.is_edit();
                self.description.perform(action);
                if edit {
                    self.dirty.insert(Field::Description);
                    self.mixed.remove(&Field::Description);
                }
            }
            Msg::ToggleLock(field) => {
                if !self.locked.remove(&field) {
                    self.locked.insert(field);
                    // Locking discards a pending edit and shows the file's value again.
                    if self.dirty.remove(&field) {
                        self.loaded.clear();
                    }
                }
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
                    Ok(book) => {
                        self.apply_book(&book);
                        if let Some(url) = book.image.clone() {
                            self.status = Some(Ok(format!("Loaded “{}”. Downloading cover…", book.title)));
                            return Task::perform(audnex::fetch_cover(url), |r| m(Msg::CoverDone(r)));
                        }
                    }
                }
            }
            Msg::CoverDone(result) => match result {
                Ok(path) => {
                    self.cover = Some(path);
                    self.embed_cover = true;
                    self.status = Some(Ok(
                        "Book details and cover loaded — review the fields, then Save Metadata.".into(),
                    ));
                }
                Err(e) => self.status = Some(Err(format!("Details loaded, but the cover download failed: {e}"))),
            },
            Msg::PickCover => return Task::perform(crate::pick_image(), |p| m(Msg::CoverPicked(p))),
            Msg::CoverPicked(p) => {
                if p.is_some() {
                    self.cover = p;
                    self.embed_cover = true;
                }
            }
            Msg::EmbedCover(b) => self.embed_cover = b,
            Msg::Clear => {
                self.reset();
                self.status = None;
                self.sync(files, selected);
            }
            Msg::Save => {
                let n = crate::targets(files, selected).len();
                if n > 1 {
                    self.confirm = true;
                } else {
                    return self.start_save(files, selected);
                }
            }
            Msg::CancelSave => self.confirm = false,
            Msg::ConfirmSave => {
                self.confirm = false;
                return self.start_save(files, selected);
            }
            Msg::JobDone(id, result) => {
                self.running = None;
                self.done += 1;
                if let Err(e) = result {
                    let name = files.iter().find(|f| f.id == id).map(|f| f.name()).unwrap_or_default();
                    self.errors.push(format!("{name}: {e}"));
                }
                let reprobe = Task::done(Message::Reprobe(vec![id]));
                return Task::batch([reprobe, self.next_job(files)]);
            }
        }
        Task::none()
    }

    fn apply_book(&mut self, b: &Book) {
        let pairs = [
            (Field::Title, &b.title),
            (Field::Subtitle, &b.subtitle),
            (Field::Authors, &b.authors),
            (Field::Narrators, &b.narrators),
            (Field::Series, &b.series),
            (Field::Genres, &b.genres),
            (Field::Year, &b.year),
            (Field::Asin, &b.asin),
            (Field::Description, &b.description),
        ];
        for (field, value) in pairs {
            if !value.is_empty() || field == Field::Subtitle || field == Field::Series {
                self.set(field, value.clone());
            }
        }
        self.extra.clear();
        if !b.series_part.is_empty() {
            self.extra.push(("series-part".into(), b.series_part.clone()));
        }
        if !b.publisher.is_empty() {
            self.extra.push(("publisher".into(), b.publisher.clone()));
        }
        if !b.language.is_empty() {
            self.extra.push(("language".into(), b.language.clone()));
        }
        self.status = Some(Ok(format!("Loaded “{}” — review the fields, then Save Metadata.", b.title)));
    }

    fn start_save(&mut self, files: &[AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        let targets = crate::targets(files, selected);
        let single = targets.len() == 1;
        let cover = if self.embed_cover { self.cover.clone() } else { None };
        let jobs: Vec<Job> = targets
            .iter()
            .map(|f| (f.id, self.changes_for(f, single), cover.clone()))
            .filter(|(_, ch, cover)| !ch.is_empty() || cover.is_some())
            .collect();
        if jobs.is_empty() {
            self.status = Some(Ok("Nothing to save.".into()));
            return Task::none();
        }
        self.total = jobs.len();
        self.done = 0;
        self.errors.clear();
        self.status = None;
        self.queue = jobs.into();
        self.next_job(files)
    }

    fn next_job(&mut self, files: &[AudioFile]) -> Task<Message> {
        while let Some((id, changes, cover)) = self.queue.pop_front() {
            let Some(file) = files.iter().find(|f| f.id == id) else {
                self.done += 1;
                continue;
            };
            self.running = Some(id);
            let info = file.info();
            let existing = info.map(|p| p.tags.clone()).unwrap_or_default();
            let cover_stream = info.and_then(|p| p.cover_stream);
            let chapters = info.and_then(|p| media::existing_chapters(&file.path, p));
            return Task::perform(
                media::write_metadata(file.path.clone(), changes, existing, cover, cover_stream, chapters),
                move |r| m(Msg::JobDone(id, r)),
            );
        }
        if self.total > 0 {
            let ok = self.done.saturating_sub(self.errors.len());
            self.status = Some(if self.errors.is_empty() {
                Ok(format!("Saved metadata to {ok} file(s)."))
            } else {
                Err(format!("Saved {ok} file(s); {} failed: {}", self.errors.len(), self.errors.join("; ")))
            });
            self.total = 0;
            self.reset();
        }
        Task::none()
    }

    // -- View ---------------------------------------------------------------

    pub fn table<'a>(&'a self, files: &'a [AudioFile], _selected: &HashSet<u64>) -> TableSpec<'a> {
        let cells = files
            .iter()
            .map(|f| (f.id, vec![cell_text(f.book_title()), cell_text(f.book_author()), cell_text(f.asin())]))
            .collect();
        TableSpec {
            name_portion: 33,
            columns: vec![
                Col { title: "Book title", portion: 18, sort: Some(SortKey::Title) },
                Col { title: "Book author", portion: 23, sort: Some(SortKey::Author) },
                Col { title: "ASIN", portion: 26, sort: Some(SortKey::Asin) },
            ],
            cells,
            rows: None,
        }
    }

    fn lock_button<'a>(&self, field: Field) -> Element<'a, Message> {
        let locked = self.locked.contains(&field);
        let (icon, color) = if locked { (Icon::Lock, ACCENT) } else { (Icon::Unlock, style::BORDER_STRONG) };
        iced::widget::tooltip(
            button(icon.view(15.0, color)).padding(4).style(style::flat_style).on_press(m(Msg::ToggleLock(field))),
            container(text(if locked { "Locked: this field will not be modified" } else { "Lock to block changes to this field" }).size(12))
                .padding([4, 8])
                .style(style::tooltip_box),
            iced::widget::tooltip::Position::Bottom,
        )
        .into()
    }

    fn field_row<'a>(&'a self, field: Field) -> Element<'a, Message> {
        let locked = self.locked.contains(&field);
        let value = self.values.get(&field).map(String::as_str).unwrap_or("");
        let placeholder = if self.mixed.contains(&field) { "(multiple values)" } else { field.placeholder() };
        let input = style::input(placeholder, value, (!locked && !self.is_running()).then_some(move |s| m(Msg::Edit(field, s))));
        let dot = style::edited_dot(self.dirty.contains(&field) && !locked);
        row![style::form_row(field.label(), 92.0, input), dot, self.lock_button(field)]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
    }

    pub fn view<'a>(&'a self, files: &'a [AudioFile], selected: &HashSet<u64>) -> Element<'a, Message> {
        let busy = self.is_running();
        let top = row![
            style::dim(format!("Editing: {}", crate::target_label(files, selected))),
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

        let col = |fields: &[Field]| {
            Column::with_children(fields.iter().map(|f| self.field_row(*f)))
                .spacing(12)
                .width(Length::FillPortion(10))
        };

        let desc_locked = self.locked.contains(&Field::Description);
        let mut editor = text_editor(&self.description)
            .height(Length::Fixed(132.0))
            .padding(8)
            .size(14)
            .style(style::editor_style);
        if !desc_locked && !busy {
            editor = editor.on_action(|a| m(Msg::Description(a)));
        }
        let desc_header = row![
            text("Description:").size(14),
            container(style::edited_dot(self.dirty.contains(&Field::Description) && !desc_locked)).padding([0, 6]),
            horizontal_space(),
            text(if self.mixed.contains(&Field::Description) { "(multiple values)" } else { "" })
                .size(12)
                .color(TEXT_DIM),
            self.lock_button(Field::Description),
        ]
        .align_y(Alignment::Center);
        let description = column![desc_header, editor].spacing(4).width(Length::FillPortion(12));

        let form = row![
            col(&[Field::Title, Field::Subtitle, Field::Authors, Field::Narrators]),
            col(&[Field::Series, Field::Genres, Field::Year, Field::Asin]),
            description,
        ]
        .spacing(28)
        .padding(iced::Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 0.0 });

        // Bottom bar: cover controls + status on the left, buttons on the right.
        let cover_label = match &self.cover {
            Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => String::new(),
        };
        let mut left = row![style::push_button("Cover…", (!busy).then_some(m(Msg::PickCover)))]
            .spacing(10)
            .align_y(Alignment::Center);
        if self.cover.is_some() {
            left = left.push(style::check("Embed cover", self.embed_cover, Some(|b| m(Msg::EmbedCover(b)))));
            left = left.push(style::dim(cover_label));
        }

        let status: Element<'a, Message> = if busy {
            text(format!("Saving {}/{}…", self.done + 1, self.total)).size(13).color(TEXT).into()
        } else {
            match &self.status {
                Some(Ok(s)) => text(s.clone()).size(13).color(style::OK).into(),
                Some(Err(s)) => text(s.clone()).size(13).color(ERROR).into(),
                None => text("").into(),
            }
        };

        let n = crate::targets(files, selected).len();
        let buttons: Vec<Element<'a, Message>> = if self.confirm {
            vec![
                text(format!("Write metadata to {n} files?")).size(14).color(TEXT).into(),
                style::push_button("Cancel", Some(m(Msg::CancelSave))).into(),
                style::push_button("Confirm", Some(m(Msg::ConfirmSave))).style(style::button_primary).into(),
            ]
        } else {
            vec![
                style::push_button("Clear", (!busy).then_some(m(Msg::Clear))).into(),
                style::push_button(
                    "Save Metadata",
                    (self.has_changes() && n > 0 && !busy).then_some(m(Msg::Save)),
                )
                .into(),
            ]
        };
        let mut bar = row![left, container(status).width(Length::Fill).padding([0, 10])]
            .spacing(10)
            .align_y(Alignment::Center);
        for b in buttons {
            bar = bar.push(b);
        }

        column![top, form, container(bar).padding(iced::Padding { top: 6.0, ..iced::Padding::ZERO })]
            .spacing(16)
            .into()
    }
}
