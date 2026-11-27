//! Edit Chapters tab: view and edit one file's chapter titles and durations,
//! apply the shared rename rule to titles, add/split/remove chapters, and save.

use std::collections::{BTreeSet, HashSet};
use std::fmt;

use iced::keyboard::Modifiers;
use iced::widget::{column, container, horizontal_space, pick_list, row, text, text_input, tooltip};
use iced::{Alignment, Element, Length, Task};

use crate::media::{self, Chapter};
use crate::rule::{RenameRule, RuleMsg};
use crate::style::{self, Icon, ERROR, TEXT, TEXT_DIM};
use crate::{AudioFile, Cell, Col, CustomRow, Message, PlayKey, TableSpec};

/// Chapters shorter than this aren't allowed (also the split limit).
const MIN_CHAPTER: f64 = 1.0;
/// Rounding slack when comparing times.
const EPS: f64 = 0.0005;
/// Chapter times read back from a file can differ from what was written by
/// this much (container time units) without counting as a change.
const TIME_TOLERANCE_MS: u64 = 2;
/// Chapters shorter than this have no real duration and are removed.
const ZERO_LENGTH: f64 = 0.001;

#[derive(Debug, Clone)]
pub struct ChapterEdit {
    pub title: String,
    pub start: f64,
    pub duration: f64,
    /// What's typed in the Duration cell (may be mid-edit or invalid).
    pub dur_text: String,
    pub dur_error: bool,
}

impl ChapterEdit {
    fn new(title: impl Into<String>, start: f64, duration: f64) -> Self {
        Self { title: title.into(), start, duration, dur_text: fmt_precise(duration), dur_error: false }
    }

    pub fn end(&self) -> f64 {
        self.start + self.duration
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChoice {
    id: u64,
    name: String,
}

impl fmt::Display for FileChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    PickFile(FileChoice),
    Title(usize, String),
    Duration(usize, String),
    /// Enter pressed in a Duration cell: apply what was typed.
    DurationSubmit(usize),
    RowClicked(usize),
    Rule(RuleMsg),
    ResetRule,
    ApplyRule,
    Add,
    Remove,
    ClearAll,
    Every(String),
    Generate,
    Revert,
    Save,
    Saved(u64, Result<(), String>),
}

fn m(msg: Msg) -> Message {
    Message::Chapters(msg)
}

fn rule_msg(r: RuleMsg) -> Message {
    Message::Chapters(Msg::Rule(r))
}

#[derive(Default)]
pub struct ChaptersState {
    file: Option<u64>,
    /// (file id, probe generation) the chapters were loaded from.
    loaded: Option<(u64, u64)>,
    chapters: Vec<ChapterEdit>,
    original: Vec<(String, u64, u64)>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    rule: RenameRule,
    every: String,
    saving: bool,
    status: Option<Result<String, String>>,
    /// Duration cell being typed in; applied on Enter or the next other action.
    editing: Option<usize>,
}

/// "h:mm:ss" / "m:ss", with milliseconds only when they aren't zero.
pub fn fmt_precise(secs: f64) -> String {
    let ms_total = (secs.max(0.0) * 1000.0).round() as u64;
    let (ms, s) = (ms_total % 1000, ms_total / 1000);
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    let base = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
    if ms == 0 {
        base
    } else {
        format!("{base}.{}", format!("{ms:03}").trim_end_matches('0'))
    }
}

/// Parses "1:02:03.5", "62:03", "3723" or "3723.25" into seconds.
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for (i, part) in parts.iter().enumerate() {
        let last = i == parts.len() - 1;
        let v: f64 = if last {
            part.parse().ok()?
        } else {
            part.parse::<u64>().ok()? as f64
        };
        if v < 0.0 || !v.is_finite() || (i > 0 && v >= 60.0) {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// Makes a chapter list usable: sorted by start, no overlaps, nothing past the
/// end of the audio, and no zero-length chapters. Returns the list and a
/// description of what was changed (empty when nothing was).
pub fn normalize(mut chapters: Vec<ChapterEdit>, file_dur: f64) -> (Vec<ChapterEdit>, Vec<String>) {
    let mut notes = Vec::new();
    // Zero-length chapters first, so they can't cut real chapters short below.
    let n = chapters.len();
    chapters.retain(|c| c.duration >= ZERO_LENGTH);
    if chapters.len() < n {
        notes.push(format!("removed {} chapter(s) with no duration", n - chapters.len()));
    }
    if chapters.windows(2).any(|w| w[1].start + EPS < w[0].start) {
        notes.push("put chapters in time order".to_string());
    }
    // Same start: shorter first, so trimming below keeps the longest one.
    chapters.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.duration.total_cmp(&b.duration)));
    let mut trimmed = 0;
    for i in 0..chapters.len().saturating_sub(1) {
        let next_start = chapters[i + 1].start;
        if chapters[i].end() > next_start + EPS {
            chapters[i].duration = (next_start - chapters[i].start).max(0.0);
            trimmed += 1;
        }
    }
    let n = chapters.len();
    chapters.retain(|c| c.duration >= ZERO_LENGTH);
    let duplicates = n - chapters.len();
    if duplicates > 0 {
        notes.push(format!("removed {duplicates} duplicate chapter(s) with the same start"));
    }
    if trimmed > duplicates {
        notes.push(format!("trimmed {} overlapping chapter(s)", trimmed - duplicates));
    }
    if file_dur > 0.0 {
        let n = chapters.len();
        chapters.retain(|c| c.start < file_dur - ZERO_LENGTH);
        if chapters.len() < n {
            notes.push(format!("dropped {} chapter(s) starting after the end of the audio", n - chapters.len()));
        }
        if let Some(last) = chapters.last_mut() {
            if last.end() > file_dur + EPS {
                last.duration = file_dur - last.start;
                notes.push(format!("ended the last chapter at the end of the audio ({})", fmt_precise(file_dur)));
            }
        }
    }
    for c in &mut chapters {
        c.dur_text = fmt_precise(c.duration);
        c.dur_error = false;
    }
    (chapters, notes)
}

impl ChaptersState {
    pub fn is_running(&self) -> bool {
        self.saving
    }

    fn signature(chapters: &[ChapterEdit]) -> Vec<(String, u64, u64)> {
        chapters
            .iter()
            .map(|c| (c.title.clone(), (c.start * 1000.0).round() as u64, (c.duration * 1000.0).round() as u64))
            .collect()
    }

    /// The file whose chapters are shown.
    pub fn current_file(&self) -> Option<u64> {
        self.file
    }

    /// (start, end) of chapter `i` as currently edited.
    pub fn chapter_span(&self, i: usize) -> Option<(f64, f64)> {
        self.chapters.get(i).map(|c| (c.start, c.end()))
    }

    pub fn chapter_title(&self, file: u64, i: usize) -> Option<String> {
        (self.file == Some(file)).then(|| self.chapters.get(i).map(|c| c.title.clone())).flatten()
    }

    /// True when there's something to save: the chapters differ from the file
    /// (or from what was last saved), or a typed duration hasn't been applied yet.
    /// Times are compared to within 2 ms, because containers store chapter
    /// times in their own units and read back a hair off what was written.
    pub fn dirty(&self) -> bool {
        let pending = self
            .editing
            .and_then(|i| self.chapters.get(i))
            .is_some_and(|c| parse_time(&c.dur_text).is_none_or(|d| (d - c.duration).abs() > EPS));
        if pending {
            return true;
        }
        let now = Self::signature(&self.chapters);
        now.len() != self.original.len()
            || now.iter().zip(&self.original).any(|(a, b)| {
                a.0 != b.0 || a.1.abs_diff(b.1) > TIME_TOLERANCE_MS || a.2.abs_diff(b.2) > TIME_TOLERANCE_MS
            })
    }

    fn file<'a>(&self, files: &'a [AudioFile]) -> Option<&'a AudioFile> {
        self.file.and_then(|id| files.iter().find(|f| f.id == id))
    }

    fn file_duration(&self, files: &[AudioFile]) -> f64 {
        self.file(files).map(|f| f.duration()).unwrap_or(0.0)
    }

    fn load(&mut self, f: &AudioFile) {
        let raw: Vec<ChapterEdit> = f
            .info()
            .map(|p| {
                p.chapter_list
                    .iter()
                    .map(|c| ChapterEdit::new(c.title.clone(), c.start, (c.end - c.start).max(0.0)))
                    .collect()
            })
            .unwrap_or_default();
        // The file's own list is the baseline, so any repairs show as unsaved changes.
        self.original = Self::signature(&raw);
        let (chapters, notes) = normalize(raw, f.duration());
        self.chapters = chapters;
        if !notes.is_empty() {
            self.status = Some(Ok(format!("Fixed this file's chapter list: {}. Save to keep the fix.", notes.join("; "))));
        }
        self.loaded = Some((f.id, f.generation));
        self.editing = None;
        self.selected.clear();
        self.anchor = None;
    }

    /// Applies a Duration cell that was being typed in.
    pub fn commit_pending(&mut self, files: &[AudioFile]) {
        let Some(i) = self.editing.take() else { return };
        let file_dur = self.file_duration(files);
        if i >= self.chapters.len() {
            return;
        }
        let text = self.chapters[i].dur_text.clone();
        match parse_time(&text) {
            None => self.chapters[i].dur_error = true,
            Some(d) => match self.set_duration(i, d, file_dur) {
                None => {
                    let c = &mut self.chapters[i];
                    c.dur_text = fmt_precise(c.duration);
                    c.dur_error = false;
                    self.status = Some(Err(
                        "No room to change that duration: the later chapters already reach the end of the file.".into(),
                    ));
                }
                Some(applied) => {
                    let c = &mut self.chapters[i];
                    c.dur_error = false;
                    c.dur_text = fmt_precise(applied);
                    self.status = if (applied - d).abs() > EPS {
                        Some(Err(format!(
                            "Duration limited to {} so the chapters fit in the file ({}).",
                            fmt_precise(applied),
                            fmt_precise(file_dur)
                        )))
                    } else {
                        None
                    };
                }
            },
        }
    }

    /// Picks the file to show and (re)loads its chapters when appropriate.
    pub fn sync(&mut self, files: &[AudioFile], selected: &HashSet<u64>) {
        let valid = |id: Option<u64>| id.filter(|id| files.iter().any(|f| f.id == *id));
        let first_selected = files.iter().find(|f| selected.contains(&f.id)).map(|f| f.id);
        let current = valid(self.file);
        // Follow the file selection, but never throw away unsaved edits.
        let wanted = match (first_selected, current) {
            (Some(s), Some(c)) if s != c && !selected.contains(&c) && !self.dirty() => Some(s),
            (_, Some(c)) => Some(c),
            (Some(s), None) => Some(s),
            (None, None) => files.first().map(|f| f.id),
        };
        if wanted != self.file {
            self.file = wanted;
            self.status = None;
        }
        let Some(f) = self.file(files) else {
            self.chapters.clear();
            self.original.clear();
            self.loaded = None;
            return;
        };
        let key = (f.id, f.generation);
        let switched = self.loaded.map(|l| l.0) != Some(f.id);
        if switched || (self.loaded != Some(key) && !self.dirty() && !self.saving) {
            self.load(f);
        }
    }

    // -- Editing ------------------------------------------------------------

    /// Longest `i` may be without pushing the last chapter past the file's end.
    fn max_duration(&self, i: usize, file_dur: f64) -> f64 {
        let last_end = self.chapters.last().map(|c| c.end()).unwrap_or(0.0);
        let after = last_end - self.chapters[i].end();
        (file_dur - self.chapters[i].start - after).max(0.0)
    }

    /// Sets chapter `i`'s duration (clamped to [MIN_CHAPTER, room left]),
    /// shifting later chapters. Returns the duration applied, or None when
    /// there's no room for even the minimum (nothing is changed then).
    pub fn set_duration(&mut self, i: usize, wanted: f64, file_dur: f64) -> Option<f64> {
        let max = self.max_duration(i, file_dur);
        if max < MIN_CHAPTER {
            return None;
        }
        let d = wanted.clamp(MIN_CHAPTER, max);
        let delta = d - self.chapters[i].duration;
        self.chapters[i].duration = d;
        for c in self.chapters.iter_mut().skip(i + 1) {
            c.start += delta;
        }
        Some(d)
    }

    /// Adds a chapter: covering the file when there are none, filling the
    /// unassigned tail when there is one, otherwise splitting a chapter in half.
    pub fn add(&mut self, file_dur: f64) -> Result<usize, String> {
        if file_dur <= 0.0 {
            return Err("The file's duration is unknown.".into());
        }
        if self.chapters.is_empty() {
            self.chapters.push(ChapterEdit::new("Chapter 1", 0.0, file_dur));
            return Ok(0);
        }
        let end = self.chapters.last().unwrap().end();
        if file_dur - end >= MIN_CHAPTER {
            let n = self.chapters.len();
            self.chapters.push(ChapterEdit::new(format!("Chapter {}", n + 1), end, file_dur - end));
            return Ok(n);
        }
        let i = self.selected.iter().next_back().copied().unwrap_or(self.chapters.len() - 1);
        let c = &self.chapters[i];
        if c.duration < 2.0 * MIN_CHAPTER {
            return Err("That chapter is too short to split.".into());
        }
        let half = (c.duration / 2.0 * 1000.0).round() / 1000.0;
        let new = ChapterEdit::new("New chapter", c.start + half, c.duration - half);
        self.chapters[i].duration = half;
        self.chapters[i].dur_text = fmt_precise(half);
        self.chapters.insert(i + 1, new);
        Ok(i + 1)
    }

    /// Removes the selected chapters; their time joins the neighbouring chapter.
    pub fn remove_selected(&mut self) {
        for &i in self.selected.iter().rev() {
            if i >= self.chapters.len() {
                continue;
            }
            let removed = self.chapters.remove(i);
            if i > 0 {
                let prev = &mut self.chapters[i - 1];
                prev.duration = removed.end() - prev.start;
                prev.dur_text = fmt_precise(prev.duration);
            } else if let Some(next) = self.chapters.first_mut() {
                next.duration = next.end() - removed.start;
                next.start = removed.start;
                next.dur_text = fmt_precise(next.duration);
            }
        }
        self.selected.clear();
        self.anchor = None;
    }

    /// Replaces all chapters with ones every `minutes` minutes.
    pub fn generate(&mut self, minutes: f64, file_dur: f64) -> Result<usize, String> {
        if !(minutes > 0.0) || file_dur <= 0.0 {
            return Err("Enter a length in minutes.".into());
        }
        let step = minutes * 60.0;
        let count = (file_dur / step).ceil() as usize;
        if count > 2000 {
            return Err("That would make more than 2000 chapters.".into());
        }
        self.chapters = (0..count)
            .map(|k| {
                let start = k as f64 * step;
                ChapterEdit::new(format!("Chapter {}", k + 1), start, (file_dur - start).min(step))
            })
            .collect();
        // Fold a tiny last piece into the previous chapter.
        if self.chapters.len() > 1 && self.chapters.last().unwrap().duration < MIN_CHAPTER {
            let last = self.chapters.pop().unwrap();
            let prev = self.chapters.last_mut().unwrap();
            prev.duration += last.duration;
            prev.dur_text = fmt_precise(prev.duration);
        }
        self.selected.clear();
        Ok(self.chapters.len())
    }

    fn targets(&self) -> Vec<usize> {
        if self.selected.is_empty() {
            (0..self.chapters.len()).collect()
        } else {
            self.selected.iter().copied().filter(|&i| i < self.chapters.len()).collect()
        }
    }

    /// New titles the rule would produce, by chapter index.
    fn preview(&self) -> Result<Vec<(usize, String)>, String> {
        let re = self.rule.build_regex().map_err(|e| format!("Invalid pattern: {e}"))?;
        self.targets()
            .into_iter()
            .enumerate()
            .map(|(k, i)| Ok((i, self.rule.transform(&self.chapters[i].title, re.as_ref(), self.rule.number_at(k))?)))
            .collect()
    }

    fn click(&mut self, i: usize, mods: Modifiers) {
        if mods.shift() {
            if let Some(a) = self.anchor {
                if !mods.command() {
                    self.selected.clear();
                }
                self.selected.extend(a.min(i)..=a.max(i));
                return;
            }
        }
        if mods.command() {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
        } else if self.selected.len() == 1 && self.selected.contains(&i) {
            self.selected.clear();
        } else {
            self.selected.clear();
            self.selected.insert(i);
        }
        self.anchor = Some(i);
    }

    pub fn update(&mut self, msg: Msg, files: &[AudioFile], mods: Modifiers) -> Task<Message> {
        let same_cell = match (&msg, self.editing) {
            (Msg::Duration(i, _), Some(e)) => *i == e,
            _ => false,
        };
        if !same_cell {
            self.commit_pending(files);
        }
        let file_dur = self.file_duration(files);
        match msg {
            Msg::PickFile(choice) => {
                if self.dirty() {
                    self.status = Some(Ok("Unsaved chapter edits were discarded.".into()));
                } else {
                    self.status = None;
                }
                self.file = Some(choice.id);
                self.loaded = None;
                if let Some(f) = self.file(files) {
                    self.load(f);
                }
            }
            Msg::Title(i, t) => {
                if let Some(c) = self.chapters.get_mut(i) {
                    c.title = t;
                }
            }
            Msg::Duration(i, t) => {
                // Just record the text; it's applied on Enter or the next action,
                // so half-typed values never shift the other chapters.
                if let Some(c) = self.chapters.get_mut(i) {
                    c.dur_error = parse_time(&t).is_none();
                    c.dur_text = t;
                    self.editing = Some(i);
                    self.status = Some(Ok("Press Enter (or click elsewhere) to apply the new duration.".into()));
                }
            }
            Msg::DurationSubmit(i) => {
                self.editing = Some(i);
                self.commit_pending(files);
            }
            Msg::RowClicked(i) => self.click(i, mods),
            Msg::Rule(r) => self.rule.update(r),
            Msg::ResetRule => self.rule = RenameRule::default(),
            Msg::ApplyRule => match self.preview() {
                Ok(new) => {
                    let changed = new.iter().filter(|(i, t)| self.chapters[*i].title != *t).count();
                    for (i, t) in new {
                        self.chapters[i].title = t;
                    }
                    // Start fresh for the next rule.
                    self.rule = RenameRule::default();
                    self.status = Some(Ok(format!("Updated {changed} chapter title(s). Click Save Chapters to write them to the file.")));
                }
                Err(e) => self.status = Some(Err(e)),
            },
            Msg::Add => match self.add(file_dur) {
                Ok(i) => {
                    self.selected = BTreeSet::from([i]);
                    self.anchor = Some(i);
                    self.status = None;
                }
                Err(e) => self.status = Some(Err(e)),
            },
            Msg::Remove => self.remove_selected(),
            Msg::ClearAll => {
                self.chapters.clear();
                self.selected.clear();
            }
            Msg::Every(s) => {
                if s.is_empty() || s.chars().all(|c| c.is_ascii_digit() || c == '.') {
                    self.every = s;
                }
            }
            Msg::Generate => match self.generate(self.every.trim().parse().unwrap_or(0.0), file_dur) {
                Ok(n) => self.status = Some(Ok(format!("Created {n} chapters. Click Save Chapters to write them to the file."))),
                Err(e) => self.status = Some(Err(e)),
            },
            Msg::Revert => {
                if let Some(f) = self.file(files) {
                    self.load(f);
                }
                self.status = None;
            }
            Msg::Save => return self.save(files),
            Msg::Saved(id, result) => {
                self.saving = false;
                match result {
                    Ok(()) => {
                        let dur = self.file_duration(files);
                        self.chapters = normalize(std::mem::take(&mut self.chapters), dur).0;
                        self.original = Self::signature(&self.chapters);
                        self.status = Some(Ok(format!("Saved {} chapter(s).", self.chapters.len())));
                    }
                    Err(e) => self.status = Some(Err(e)),
                }
                return Task::done(Message::Reprobe(vec![id]));
            }
        }
        Task::none()
    }

    fn validate(&self, f: &AudioFile) -> Result<Vec<Chapter>, String> {
        if !media::supports_chapters(&f.path) {
            return Err(format!(
                ".{} files can't store chapters; convert to M4B first.",
                media::extension_lower(&f.path)
            ));
        }
        if self.chapters.iter().any(|c| c.dur_error) {
            return Err("Fix the highlighted durations first.".into());
        }
        let dur = f.duration();
        let (clean, _) = normalize(self.chapters.clone(), dur);
        let mut out: Vec<Chapter> = Vec::with_capacity(clean.len());
        for c in &clean {
            let start_ms = (c.start * 1000.0).round() as u64;
            let end_ms = (c.end() * 1000.0).round() as u64;
            // Milliseconds can collapse very short chapters; never write empty or backwards ones.
            if end_ms <= start_ms || out.last().is_some_and(|p| start_ms < p.end_ms) {
                continue;
            }
            out.push(Chapter { title: c.title.clone(), start_ms, end_ms });
        }
        Ok(out)
    }

    fn save(&mut self, files: &[AudioFile]) -> Task<Message> {
        let Some(f) = self.file(files) else { return Task::none() };
        let list = match self.validate(f) {
            Ok(l) => l,
            Err(e) => {
                self.status = Some(Err(e));
                return Task::none();
            }
        };
        self.saving = true;
        self.status = None;
        let id = f.id;
        let info = f.info();
        let tags = info.map(|p| p.tags.clone()).unwrap_or_default();
        let cover_stream = info.and_then(|p| p.cover_stream);
        Task::perform(
            media::write_metadata(f.path.clone(), vec![], tags, None, cover_stream, Some(list)),
            move |r| m(Msg::Saved(id, r)),
        )
    }

    // -- View ---------------------------------------------------------------

    pub fn table<'a>(&'a self, files: &'a [AudioFile]) -> TableSpec<'a> {
        let preview = self.preview().unwrap_or_default();
        let busy = self.saving;
        let rows = self
            .chapters
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let new_title = preview.iter().find(|(j, _)| *j == i).map(|(_, t)| t.clone());
                // Every row shows a title: the rule's result (bright when it changes
                // something) for targeted chapters, the current title otherwise.
                let new_cell = match new_title {
                    Some(t) if t != c.title => Cell::colored(t, TEXT, 14.0),
                    _ => Cell::colored(c.title.clone(), TEXT_DIM, 14.0),
                };
                let title = text_input("Chapter title", &c.title)
                    .size(14)
                    .padding([2, 6])
                    .style(style::input_cell)
                    .on_input_maybe((!busy).then_some(move |t| m(Msg::Title(i, t))));
                let duration = text_input("h:mm:ss", &c.dur_text)
                    .size(14)
                    .padding([2, 6])
                    .style(if c.dur_error { style::input_cell_error } else { style::input_cell })
                    .on_input_maybe((!busy).then_some(move |t| m(Msg::Duration(i, t))))
                    .on_submit(m(Msg::DurationSubmit(i)));
                CustomRow {
                    selected: self.selected.contains(&i),
                    on_press: m(Msg::RowClicked(i)),
                    play: self.file.map(|id| PlayKey::Chapter(id, i)),
                    cells: vec![
                        Cell::colored(format!("{}", i + 1), TEXT_DIM, 14.0),
                        Cell::Widget(title.into()),
                        new_cell,
                        Cell::colored(fmt_precise(c.start), TEXT, 14.0),
                        Cell::colored(fmt_precise(c.end()), TEXT, 14.0),
                        Cell::Widget(duration.into()),
                    ],
                }
            })
            .collect();
        let empty = match self.file(files) {
            None => "Add an audio file to edit its chapters.",
            Some(f) if !media::supports_chapters(&f.path) => "This file type can't store chapters. Convert it to M4B first.",
            Some(_) => "This file has no chapters. Click + to add one, or use “Split every … min”.",
        };
        TableSpec {
            name_portion: 0,
            columns: vec![
                Col { title: "#", portion: 5, sort: None },
                Col { title: "Title", portion: 36, sort: None },
                Col { title: "New title", portion: 27, sort: None },
                Col { title: "Start", portion: 10, sort: None },
                Col { title: "End", portion: 10, sort: None },
                Col { title: "Duration", portion: 12, sort: None },
            ],
            cells: Default::default(),
            rows: Some((rows, empty)),
        }
    }

    /// The add / remove / clear chapter buttons under the table.
    pub fn buttons<'a>(&'a self, files: &'a [AudioFile], player: Option<Element<'a, Message>>) -> Element<'a, Message> {
        let busy = self.saving;
        let has_file = self.file(files).is_some_and(|f| media::supports_chapters(&f.path) && f.duration() > 0.0);
        let tip = |b: iced::widget::Button<'a, Message>, label: &'a str| -> Element<'a, Message> {
            tooltip(
                b,
                container(text(label).size(12)).padding([3, 8]).style(style::tooltip_box),
                tooltip::Position::Top,
            )
            .into()
        };
        let total = self.file_duration(files);
        let covered = self.chapters.last().map(|c| c.end()).unwrap_or(0.0);
        let summary = if self.file.is_some() {
            let mut s = format!("{} chapter(s) · {} of {}", self.chapters.len(), fmt_precise(covered), fmt_precise(total));
            if total - covered >= MIN_CHAPTER && !self.chapters.is_empty() {
                s.push_str(&format!(" · {} unassigned", fmt_precise(total - covered)));
            }
            if !self.selected.is_empty() {
                s.push_str(&format!(" · {} selected", self.selected.len()));
            }
            if self.dirty() {
                s.push_str(" · unsaved changes");
            }
            s
        } else {
            String::new()
        };
        let mut r = row![text(summary).size(12).color(TEXT_DIM), horizontal_space()]
            .spacing(6)
            .align_y(Alignment::Center);
        if let Some(p) = player {
            r = r.push(p).push(iced::widget::Space::with_width(12));
        }
        r.push(row![
            tip(
                style::icon_button(Icon::Plus, (has_file && !busy).then_some(m(Msg::Add))),
                "Add a chapter (fills unassigned time, or splits the selected/last chapter)"
            ),
            tip(
                style::icon_button(Icon::Minus, (!self.selected.is_empty() && !busy).then_some(m(Msg::Remove))),
                "Remove the selected chapters (their time joins the neighbouring chapter)"
            ),
            tip(
                style::icon_button(Icon::Clear, (!self.chapters.is_empty() && !busy).then_some(m(Msg::ClearAll))),
                "Remove all chapters"
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center))
        .into()
    }

    pub fn view<'a>(&'a self, files: &'a [AudioFile]) -> Element<'a, Message> {
        let busy = self.saving;
        let choices: Vec<FileChoice> = files.iter().map(|f| FileChoice { id: f.id, name: f.name() }).collect();
        let current = self.file(files).map(|f| FileChoice { id: f.id, name: f.name() });
        let file_row = row![
            style::label("File:"),
            pick_list(choices, current, |c| m(Msg::PickFile(c)))
                .placeholder("No files")
                .text_size(14)
                .padding([6, 10])
                .style(style::pick_style)
                .menu_style(style::menu_style)
                .width(Length::Fixed(460.0)),
            horizontal_space(),
            style::label("Split every"),
            style::input("30", &self.every, (!busy).then_some(|s| m(Msg::Every(s))))
                .on_submit(m(Msg::Generate))
                .width(Length::Fixed(64.0)),
            style::label("min"),
            style::push_button(
                "Split",
                (!busy && !self.every.trim().is_empty() && self.file_duration(files) > 0.0).then_some(m(Msg::Generate))
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let applies = if self.selected.is_empty() {
            format!("all {} chapters", self.chapters.len())
        } else {
            format!("{} selected chapter(s)", self.selected.len())
        };
        let (rule_top, panel) = self.rule.view(rule_msg, false, applies, None);

        let preview = self.preview();
        let would_change = preview
            .as_ref()
            .map(|p| p.iter().filter(|(i, t)| self.chapters[*i].title != *t).count())
            .unwrap_or(0);
        let status: Element<'a, Message> = match (&preview, &self.status) {
            (Err(e), _) => text(e.clone()).size(13).color(ERROR).into(),
            (_, Some(Ok(s))) => text(s.clone()).size(13).color(style::OK).into(),
            (_, Some(Err(s))) => text(s.clone()).size(13).color(ERROR).into(),
            _ if busy => text("Saving chapters…").size(13).color(TEXT).into(),
            _ => text("").into(),
        };
        let can_save = !busy && self.file(files).is_some_and(|f| media::supports_chapters(&f.path)) && self.dirty();
        let bar = row![
            container(status).width(Length::Fill),
            style::push_button("Reset Rule", (!busy).then_some(m(Msg::ResetRule))),
            style::push_button("Apply Rule", (would_change > 0 && !busy).then_some(m(Msg::ApplyRule))),
            style::push_button("Revert", (self.dirty() && !busy).then_some(m(Msg::Revert))),
            style::push_button("Save Chapters", can_save.then_some(m(Msg::Save))),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        column![file_row, rule_top, panel, container(bar).padding(iced::Padding { top: 6.0, ..iced::Padding::ZERO })]
            .spacing(12)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(durs: &[f64]) -> ChaptersState {
        let mut s = ChaptersState::default();
        let mut start = 0.0;
        for (i, d) in durs.iter().enumerate() {
            s.chapters.push(ChapterEdit::new(format!("Chapter {}", i + 1), start, *d));
            start += d;
        }
        s
    }

    fn durs(s: &ChaptersState) -> Vec<f64> {
        s.chapters.iter().map(|c| c.duration).collect()
    }

    fn starts(s: &ChaptersState) -> Vec<f64> {
        s.chapters.iter().map(|c| c.start).collect()
    }

    fn edit(title: &str, start: f64, dur: f64) -> ChapterEdit {
        ChapterEdit::new(title, start, dur)
    }

    #[test]
    fn normalize_repairs_messy_chapter_lists() {
        let messy = vec![
            edit("C", 40.0, 20.0),
            edit("A", 0.0, 25.0),      // overlaps B by 5 s
            edit("Zero", 20.0, 0.0),   // no duration
            edit("B", 20.0, 20.0),
            edit("Dup", 40.0, 0.0),    // zero-length duplicate start
            edit("Late", 70.0, 5.0),   // starts after the 65 s of audio
            edit("D", 60.0, 30.0),     // runs past the end
        ];
        let (clean, notes) = normalize(messy, 65.0);
        let got: Vec<(&str, f64, f64)> = clean.iter().map(|c| (c.title.as_str(), c.start, c.end())).collect();
        assert_eq!(got, vec![("A", 0.0, 20.0), ("B", 20.0, 40.0), ("C", 40.0, 60.0), ("D", 60.0, 65.0)], "{notes:?}");
        assert!(clean.windows(2).all(|w| w[0].end() <= w[1].start + EPS));
        assert!(notes.iter().any(|n| n.contains("no duration")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("time order")), "{notes:?}");
        // An already-clean list is left alone.
        let (same, notes) = normalize(clean.clone(), 65.0);
        assert!(notes.is_empty());
        assert_eq!(same.len(), clean.len());
    }

    #[test]
    fn no_room_means_no_change_instead_of_zero_length() {
        // Chapters already fill the file: chapter 0 can't grow and must not collapse.
        let mut s = state(&[10.0, 10.0]);
        let before = durs(&s);
        // A file "shorter" than the chapters (e.g. an inaccurate duration) leaves no room at all.
        assert_eq!(s.set_duration(1, 30.0, 5.0), None);
        assert_eq!(durs(&s), before);
        assert!(s.chapters.iter().all(|c| c.duration >= MIN_CHAPTER));
    }

    #[test]
    fn typing_a_duration_only_applies_on_enter_or_another_action() {
        let mut s = state(&[100.0, 100.0, 100.0]);
        let file = AudioFile {
            id: 1,
            path: "/tmp/x.m4b".into(),
            probe: Some(Ok(media::Probe { duration: 300.0, ..Default::default() })),
            generation: 0,
        };
        s.file = Some(1);
        let files = std::slice::from_ref(&file);
        let mods = Modifiers::default();
        // Half-typed values ("1", "1:", "1:3") must not shift anything.
        for t in ["1", "1:", "1:3"] {
            let _ = s.update(Msg::Duration(0, t.into()), files, mods);
            assert_eq!(starts(&s), [0.0, 100.0, 200.0], "after typing {t:?}");
        }
        let _ = s.update(Msg::Duration(0, "1:30".into()), files, mods);
        let _ = s.update(Msg::DurationSubmit(0), files, mods);
        assert_eq!(durs(&s), [90.0, 100.0, 100.0]);
        assert_eq!(starts(&s), [0.0, 90.0, 190.0]);
        // Clicking another row also applies a pending edit.
        let _ = s.update(Msg::Duration(1, "50".into()), files, mods);
        let _ = s.update(Msg::RowClicked(2), files, mods);
        assert_eq!(starts(&s), [0.0, 90.0, 140.0]);
        assert_eq!(s.chapters[1].dur_text, "0:50");
    }

    #[test]
    fn save_is_enabled_only_for_real_changes() {
        let mut s = state(&[10.0, 20.0]);
        s.original = ChaptersState::signature(&s.chapters);
        assert!(!s.dirty(), "nothing changed");
        // Read-back rounding (a millisecond off) isn't a change.
        s.chapters[1].start += 0.0011;
        assert!(!s.dirty(), "sub-tolerance difference");
        s.chapters[1].start -= 0.0011;
        // A typed-but-not-applied duration is a change…
        s.editing = Some(0);
        s.chapters[0].dur_text = "12".into();
        assert!(s.dirty(), "pending edit");
        // …unless it's the same value…
        s.chapters[0].dur_text = "0:10".into();
        assert!(!s.dirty(), "pending edit with the same value");
        // …and invalid text counts too (Save then explains what to fix).
        s.chapters[0].dur_text = "1:7x".into();
        assert!(s.dirty(), "invalid pending text");
        s.editing = None;
        s.chapters[0].dur_text = fmt_precise(10.0);
        // Title changes and real time changes are changes.
        s.chapters[1].title = "Renamed".into();
        assert!(s.dirty());
    }

    #[test]
    fn time_parsing_and_formatting() {
        assert_eq!(parse_time("1:02:03.5"), Some(3723.5));
        assert_eq!(parse_time("62:03"), Some(3723.0));
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1:60"), None);
        assert_eq!(parse_time("abc"), None);
        assert_eq!(parse_time(""), None);
        assert_eq!(fmt_precise(3723.5), "1:02:03.5");
        assert_eq!(fmt_precise(65.0), "1:05");
        assert_eq!(fmt_precise(parse_time("12:34.25").unwrap()), "12:34.25");
    }

    #[test]
    fn adding_chapters_to_a_file_without_any() {
        let mut s = ChaptersState::default();
        // First chapter covers the whole file.
        assert_eq!(s.add(600.0), Ok(0));
        assert_eq!(durs(&s), [600.0]);
        // Shorten it; the next + fills the rest.
        s.set_duration(0, 240.0, 600.0);
        assert_eq!(s.add(600.0), Ok(1));
        assert_eq!(starts(&s), [0.0, 240.0]);
        assert_eq!(durs(&s), [240.0, 360.0]);
        // No time left: + splits the last chapter in half.
        assert_eq!(s.add(600.0), Ok(2));
        assert_eq!(durs(&s), [240.0, 180.0, 180.0]);
        assert_eq!(s.chapters[2].start, 420.0);
    }

    #[test]
    fn durations_ripple_and_never_exceed_the_file() {
        let mut s = state(&[100.0, 100.0, 100.0]);
        // Shorter: later chapters move earlier, leaving unassigned time at the end.
        assert_eq!(s.set_duration(0, 50.0, 300.0), Some(50.0));
        assert_eq!(starts(&s), [0.0, 50.0, 150.0]);
        // Longer than the room left: clamped so the last chapter ends at the file's end.
        assert_eq!(s.set_duration(1, 500.0, 300.0), Some(150.0));
        assert_eq!(starts(&s), [0.0, 50.0, 200.0]);
        assert!((s.chapters.last().unwrap().end() - 300.0).abs() < EPS);
        // The last chapter can't run past the end either.
        assert_eq!(s.set_duration(2, 1000.0, 300.0), Some(100.0));
        // Never below the minimum.
        assert_eq!(s.set_duration(2, 0.0, 300.0), Some(MIN_CHAPTER));
    }

    #[test]
    fn removing_merges_time_into_neighbours() {
        let mut s = state(&[10.0, 20.0, 30.0]);
        s.selected = BTreeSet::from([1]);
        s.remove_selected();
        assert_eq!(durs(&s), [30.0, 30.0]);
        s.selected = BTreeSet::from([0]);
        s.remove_selected();
        assert_eq!(starts(&s), [0.0]);
        assert_eq!(durs(&s), [60.0]);
    }

    #[test]
    fn split_every_n_minutes() {
        let mut s = ChaptersState::default();
        assert_eq!(s.generate(10.0, 25.0 * 60.0), Ok(3));
        assert_eq!(durs(&s), [600.0, 600.0, 300.0]);
        // A sub-second remainder is folded into the last full chapter.
        assert_eq!(s.generate(1.0, 120.4), Ok(2));
        assert!((s.chapters[1].duration - 60.4).abs() < EPS);
        assert!(s.generate(0.0, 100.0).is_err());
    }

    #[test]
    fn rule_applies_to_selected_titles_with_numbering() {
        let mut s = state(&[10.0, 10.0, 10.0]);
        s.rule.use_regex = true;
        s.rule.find = r"^Chapter (\d+)$".into();
        s.rule.replace = r"Part %02n".replace("%02n", "%0n");
        s.selected = BTreeSet::from([0, 2]);
        let preview = s.preview().unwrap();
        assert_eq!(preview, vec![(0, "Part 01".to_string()), (2, "Part 02".to_string())]);
        let _ = s.update(Msg::ApplyRule, &[], Modifiers::default());
        let titles: Vec<&str> = s.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Part 01", "Chapter 2", "Part 02"]);
        // The rule resets after being applied.
        assert!(s.rule.find.is_empty() && s.rule.replace.is_empty() && !s.rule.use_regex);
    }

    #[test]
    fn invalid_duration_text_is_flagged_not_applied() {
        let mut s = state(&[10.0, 10.0]);
        let _ = s.update(Msg::Duration(0, "1:7x".into()), &[], Modifiers::default());
        assert!(s.chapters[0].dur_error);
        assert_eq!(s.chapters[0].duration, 10.0);
    }
}

#[cfg(test)]
mod io_tests {
    use super::*;
    use std::path::Path;

    /// Add chapters to a chapterless MP3 and save them: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn add_and_save_chapters_on_a_real_file() {
        let path = media::temp_path("nochap.mp3");
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("test-audio/moose1.mp3"), &path).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let probe = rt.block_on(media::probe(path.clone())).unwrap();
        assert!(probe.chapter_list.is_empty());
        let total = probe.duration;
        let file = AudioFile { id: 1, path: path.clone(), probe: Some(Ok(probe)), generation: 1 };

        let mut s = ChaptersState::default();
        s.sync(std::slice::from_ref(&file), &HashSet::new());
        assert_eq!(s.file, Some(1));
        let mods = Modifiers::default();
        let files = std::slice::from_ref(&file);
        let _ = s.update(Msg::Add, files, mods); // whole file
        let _ = s.update(Msg::Duration(0, "1.25".into()), files, mods);
        let _ = s.update(Msg::Add, files, mods); // fills the rest
        // Try to make the first chapter longer than the file: clamped.
        let _ = s.update(Msg::Duration(0, "99".into()), files, mods);
        assert!((s.chapters.last().unwrap().end() - total).abs() < 0.001);
        let _ = s.update(Msg::Duration(0, "1.25".into()), files, mods);
        s.rule.mode = crate::rule::Mode::PrefixSuffix;
        s.rule.prefix = "Part %0n: ".into();
        s.selected.clear();
        let _ = s.update(Msg::ApplyRule, files, mods);

        let list = s.validate(&file).unwrap();
        rt.block_on(media::write_metadata(path.clone(), vec![], Default::default(), None, None, Some(list))).unwrap();
        let after = rt.block_on(media::probe(path.clone())).unwrap();
        let got: Vec<(String, f64)> = after.chapter_list.iter().map(|c| (c.title.clone(), (c.start * 100.0).round() / 100.0)).collect();
        assert_eq!(got, vec![("Part 01: Chapter 1".into(), 0.0), ("Part 02: Chapter 2".into(), 1.25)]);
        assert!((after.chapter_list[1].end - total).abs() < 0.05, "{:?}", after.chapter_list);
        std::fs::remove_file(&path).unwrap();
    }
}

#[cfg(test)]
mod repro_tests {
    use super::*;

    fn make_book(ext: &str) -> std::path::PathBuf {
        let path = media::temp_path(&format!("repro.{ext}"));
        let meta = media::temp_path("repro-chapters.txt");
        std::fs::write(&meta, media::ffmetadata(&[("title".into(), "Book".into())], &[
            Chapter { title: "One".into(), start_ms: 0, end_ms: 15_000 },
            Chapter { title: "Two".into(), start_ms: 15_000, end_ms: 30_000 },
            Chapter { title: "Three".into(), start_ms: 30_000, end_ms: 45_000 },
            Chapter { title: "Four".into(), start_ms: 45_000, end_ms: 60_000 },
        ])).unwrap();
        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=300:d=60", "-f", "ffmetadata", "-i"]).arg(&meta);
        cmd.args(["-map", "0:a", "-map_metadata", "1", "-map_chapters", "1"]);
        if ext == "m4b" { cmd.args(["-c:a", "aac", "-b:a", "48k"]); } else { cmd.args(["-c:a", "libmp3lame", "-b:a", "48k", "-id3v2_version", "3"]); }
        assert!(cmd.arg(&path).status().unwrap().success());
        std::fs::remove_file(meta).ok();
        path
    }

    fn reload(rt: &tokio::runtime::Runtime, path: &std::path::Path, gen: u64) -> AudioFile {
        let probe = rt.block_on(media::probe(path.to_path_buf())).unwrap();
        AudioFile { id: 1, path: path.to_path_buf(), probe: Some(Ok(probe)), generation: gen }
    }

    fn dump(label: &str, f: &AudioFile) -> Vec<(String, f64, f64)> {
        let list: Vec<(String, f64, f64)> = f.info().unwrap().chapter_list.iter().map(|c| (c.title.clone(), c.start, c.end)).collect();
        eprintln!("--- {label}");
        for (t, s, e) in &list { eprintln!("    {s:8.3} -> {e:8.3}  ({:6.3})  {t}", e - s); }
        list
    }

    /// After saving and re-reading the file, nothing should count as unsaved.
    #[test]
    #[ignore]
    fn save_button_clears_after_saving() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for ext in ["m4b", "mp3"] {
            let path = make_book(ext);
            let file = reload(&rt, &path, 1);
            let mods = Modifiers::default();
            let mut s = ChaptersState::default();
            s.sync(std::slice::from_ref(&file), &HashSet::new());
            assert!(!s.dirty(), "{ext}: freshly loaded");
            for (i, d) in [(0usize, "12.345"), (1, "7.1"), (2, "13.333")] {
                let files = std::slice::from_ref(&file);
                let _ = s.update(Msg::Duration(i, d.into()), files, mods);
                let _ = s.update(Msg::DurationSubmit(i), files, mods);
            }
            let _ = s.update(Msg::Title(3, "Finale".into()), std::slice::from_ref(&file), mods);
            assert!(s.dirty(), "{ext}: edited");
            let list = s.validate(&file).unwrap();
            rt.block_on(media::write_metadata(path.clone(), vec![], file.info().unwrap().tags.clone(), None, file.info().unwrap().cover_stream, Some(list))).unwrap();
            let _ = s.update(Msg::Saved(1, Ok(())), std::slice::from_ref(&file), mods);
            assert!(!s.dirty(), "{ext}: just saved");
            let file = reload(&rt, &path, 2); // what the app's re-probe produces
            s.sync(std::slice::from_ref(&file), &HashSet::new());
            let raw: Vec<_> = file.info().unwrap().chapter_list.iter().map(|c| (c.start, c.end)).collect();
            eprintln!("{ext} re-read: {raw:?}");
            assert!(!s.dirty(), "{ext}: Save should be disabled after re-reading the saved file");
            std::fs::remove_file(&path).ok();
        }
    }

    #[test]
    #[ignore]
    fn repeated_edit_and_save_cycles() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for ext in ["m4b", "mp3"] {
            eprintln!("\n===== {ext}");
            let path = make_book(ext);
            if std::env::var_os("REPRO_CUSTOM_TAGS").is_some() {
                let f0 = reload(&rt, &path, 0);
                rt.block_on(media::write_metadata(path.clone(), vec![("asin".into(), "B08G9PRS1K".into()), ("series".into(), "Saga".into())], f0.info().unwrap().tags.clone(), None, None, None)).unwrap();
            }
            let mut file = reload(&rt, &path, 1);
            dump("original", &file);
            let mods = Modifiers::default();
            let mut s = ChaptersState::default();
            for cycle in 1..=3u64 {
                s.sync(std::slice::from_ref(&file), &HashSet::new());
                let files = std::slice::from_ref(&file);
                match cycle {
                    1 => { let _ = s.update(Msg::Duration(1, "10".into()), files, mods); let _ = s.update(Msg::DurationSubmit(1), files, mods); let _ = s.update(Msg::Title(0, "Uno".into()), files, mods); }
                    2 => { s.selected = BTreeSet::from([2]); let _ = s.update(Msg::Remove, files, mods); let _ = s.update(Msg::Duration(0, "20".into()), files, mods); let _ = s.update(Msg::DurationSubmit(0), files, mods); }
                    _ => { let _ = s.update(Msg::Add, files, mods); }
                }
                let edited: Vec<(String, f64, f64)> = s.chapters.iter().map(|c| (c.title.clone(), c.start, c.end())).collect();
                eprintln!("--- cycle {cycle} edited in app:");
                for (t, a, b) in &edited { eprintln!("    {a:8.3} -> {b:8.3}  {t}"); }
                let list = s.validate(&file).unwrap();
                rt.block_on(media::write_metadata(path.clone(), vec![], file.info().unwrap().tags.clone(), None, file.info().unwrap().cover_stream, Some(list))).unwrap();
                file = reload(&rt, &path, cycle + 1);
                let got = dump(&format!("cycle {cycle} saved, read back"), &file);
                let ok = got.len() == edited.len()
                    && got.iter().zip(&edited).all(|(g, e)| g.0 == e.0 && (g.1 - e.1).abs() < 0.05 && (g.2 - e.2).abs() < 0.05);
                eprintln!("    => {}", if ok { "MATCHES" } else { "MISMATCH" });
            }
            std::fs::remove_file(&path).ok();
        }
    }
}

#[cfg(test)]
mod messy_io_tests {
    use super::*;
    use std::path::Path;

    fn book_with_chapters(ext: &str, raw_meta: &str) -> std::path::PathBuf {
        let path = media::temp_path(&format!("messy.{ext}"));
        let meta = media::temp_path("messy.txt");
        std::fs::write(&meta, raw_meta).unwrap();
        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=300:d=60", "-f", "ffmetadata", "-i"]).arg(&meta);
        cmd.args(["-map", "0:a", "-map_chapters", "1"]);
        if ext == "m4b" { cmd.args(["-c:a", "aac", "-b:a", "48k"]); } else { cmd.args(["-c:a", "libmp3lame", "-b:a", "48k", "-id3v2_version", "3"]); }
        assert!(cmd.arg(&path).status().unwrap().success());
        std::fs::remove_file(meta).ok();
        path
    }

    /// `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn messy_chapters_are_cleaned_and_saved_in_order() {
        // Overlapping, zero-length and past-the-end chapters, like files from other tools.
        let raw = ";FFMETADATA1\n\
[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=25000\ntitle=A\n\
[CHAPTER]\nTIMEBASE=1/1000\nSTART=20000\nEND=20000\ntitle=Zero\n\
[CHAPTER]\nTIMEBASE=1/1000\nSTART=20000\nEND=40000\ntitle=B\n\
[CHAPTER]\nTIMEBASE=1/1000\nSTART=40000\nEND=90000\ntitle=C\n";
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for ext in ["m4b", "mp3"] {
            let path = book_with_chapters(ext, raw);
            let probe = rt.block_on(media::probe(path.clone())).unwrap();
            eprintln!("{ext} as stored: {:?}", probe.chapter_list.iter().map(|c| (c.title.clone(), c.start, c.end)).collect::<Vec<_>>());
            let total = probe.duration;
            let file = AudioFile { id: 1, path: path.clone(), probe: Some(Ok(probe)), generation: 1 };
            let mut s = ChaptersState::default();
            s.sync(std::slice::from_ref(&file), &HashSet::new());
            assert!(s.dirty(), "{ext}: repairs should count as unsaved changes");
            let list = s.validate(&file).unwrap();
            rt.block_on(media::write_metadata(path.clone(), vec![], Default::default(), None, file.info().unwrap().cover_stream, Some(list))).unwrap();
            let after = rt.block_on(media::probe(path.clone())).unwrap();
            let got: Vec<(String, f64, f64)> = after.chapter_list.iter().map(|c| (c.title.clone(), (c.start * 10.0).round() / 10.0, (c.end * 10.0).round() / 10.0)).collect();
            eprintln!("{ext} after save: {got:?}");
            assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["A", "B", "C"], "{ext}");
            assert!(after.chapter_list.windows(2).all(|w| w[0].end <= w[1].start + 0.01), "{ext}: out of order or overlapping");
            assert!(after.chapter_list.iter().all(|c| c.end - c.start > 0.5), "{ext}: zero-length chapter written");
            assert!(after.chapter_list.last().unwrap().end <= total + 0.05, "{ext}: past the end");
            std::fs::remove_file(&path).ok();
        }
    }

    /// Tag-only saves used to move MP3 chapters 25 ms earlier each time.
    #[test]
    #[ignore]
    fn mp3_tag_saves_do_not_drift_chapters() {
        let raw = ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=30000\ntitle=A\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=30000\nEND=60000\ntitle=B\n";
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let path = book_with_chapters("mp3", raw);
        let first = rt.block_on(media::probe(path.clone())).unwrap();
        for round in 0..3 {
            let p = rt.block_on(media::probe(path.clone())).unwrap();
            let chapters = media::existing_chapters(&path, &p);
            rt.block_on(media::write_metadata(path.clone(), vec![("album".into(), format!("Round {round}"))], p.tags.clone(), None, p.cover_stream, chapters)).unwrap();
        }
        let last = rt.block_on(media::probe(path.clone())).unwrap();
        for (a, b) in first.chapter_list.iter().zip(&last.chapter_list) {
            assert!((a.start - b.start).abs() < 0.002 && (a.end - b.end).abs() < 0.002, "drifted: {a:?} -> {b:?}");
        }
        assert_eq!(last.tags.get("album").map(String::as_str), Some("Round 2"));
        std::fs::remove_file(&path).ok();
        let _ = Path::new("");
    }
}

#[cfg(test)]
mod user_file_repro {
    use super::*;

    /// Reproduces the user's steps on their file (read-only). Set REPRO_FILE.
    #[test]
    #[ignore]
    fn rename_three_then_click_row_nine() {
        let Some(path) = std::env::var_os("REPRO_FILE") else { return };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let probe = rt.block_on(media::probe(path.clone().into())).unwrap();
        let file = AudioFile { id: 1, path: path.into(), probe: Some(Ok(probe)), generation: 1 };
        let files = std::slice::from_ref(&file);
        let mods = Modifiers::default();
        let mut s = ChaptersState::default();
        s.sync(files, &HashSet::new());
        let show = |label: &str, s: &ChaptersState| {
            eprintln!("--- {label} (dirty={})", s.dirty());
            for (i, c) in s.chapters.iter().enumerate() {
                eprintln!("  {:>2} {:>10} {:>10}  {:?}", i + 1, fmt_precise(c.start), fmt_precise(c.end()), c.title);
            }
        };
        eprintln!("status after load: {:?}", s.status);
        show("loaded", &s);
        let n = s.chapters.len();
        for (i, t) in [(n - 1, "Afterword and Acknowlegments"), (n - 2, "Epilogue"), (0, "Intro and Chapter 1")] {
            // Typing happens one character at a time.
            let mut typed = String::new();
            for ch in t.chars() {
                typed.push(ch);
                let _ = s.update(Msg::Title(i, typed.clone()), files, mods);
                s.sync(files, &HashSet::new()); // the app syncs after every message
            }
        }
        show("after renames", &s);
        let _ = s.update(Msg::RowClicked(8), files, mods);
        s.sync(files, &HashSet::new());
        show("after clicking chapter 9", &s);
        // Save to a scratch path given in REPRO_SAVE_TO (a copy), then read it back.
        if let Some(out) = std::env::var_os("REPRO_SAVE_TO") {
            let out = std::path::PathBuf::from(out);
            let list = s.validate(&file).unwrap();
            rt.block_on(media::write_metadata(out.clone(), vec![], file.info().unwrap().tags.clone(), None, file.info().unwrap().cover_stream, Some(list))).unwrap();
            let after = rt.block_on(media::probe(out)).unwrap();
            eprintln!("--- saved copy, read back:");
            for (i, c) in after.chapter_list.iter().enumerate() {
                eprintln!("  {:>2} {:>10} {:>10}  {:?}", i + 1, fmt_precise(c.start), fmt_precise(c.end), c.title);
            }
            let ok = after.chapter_list.len() == s.chapters.len()
                && after.chapter_list.iter().zip(&s.chapters).all(|(a, b)| a.title == b.title && (a.start - b.start).abs() < 0.01);
            eprintln!("=> {}", if ok { "MATCHES what the table showed" } else { "MISMATCH" });
            assert!(ok);
        }
    }
}
