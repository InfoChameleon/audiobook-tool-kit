//! File Rename tab: applies the shared rename rule to file names, with a live
//! "New name" column, confirmation, and undo.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length, Task};

use crate::rule::{RenameRule, RuleMsg};
use crate::style::{self, ERROR, TEXT, TEXT_DIM};
use crate::{AudioFile, Cell, Col, Message, TableSpec};

#[derive(Debug, Clone)]
pub enum Msg {
    Rule(RuleMsg),
    Clear,
    RequestRename,
    Confirm,
    Cancel,
    Undo,
}

fn m(msg: Msg) -> Message {
    Message::Rename(msg)
}

fn rule_msg(r: RuleMsg) -> Message {
    Message::Rename(Msg::Rule(r))
}

#[derive(Default)]
pub struct RenameState {
    rule: RenameRule,
    confirm: bool,
    status: Option<Result<String, String>>,
    /// (current path, previous path) pairs from the last rename.
    undo: Vec<(PathBuf, PathBuf)>,
}

pub struct PreviewRow {
    pub new: String,
    pub from: PathBuf,
    pub to: PathBuf,
    pub problem: Option<String>,
}

pub struct Preview {
    pub rows: HashMap<u64, PreviewRow>,
    pub error: Option<String>,
    pub changes: usize,
    pub problems: Vec<String>,
}

impl RenameState {
    pub fn preview(&self, files: &[AudioFile], selected: &HashSet<u64>) -> Preview {
        let targets = crate::targets(files, selected);
        let (re, mut error) = match self.rule.build_regex() {
            Ok(re) => (re, None),
            Err(e) => (None, Some(format!("Invalid pattern: {e}"))),
        };

        let mut rows: HashMap<u64, PreviewRow> = HashMap::new();
        let mut order = Vec::new();
        for (i, f) in targets.iter().enumerate() {
            let old = f.name();
            let new = match self.rule.new_name(&old, re.as_ref(), self.rule.number_at(i)) {
                Ok(n) => n,
                Err(e) => {
                    error.get_or_insert(format!("Regex error: {e}"));
                    old.clone()
                }
            };
            let to = f.path.with_file_name(&new);
            order.push(f.id);
            rows.insert(f.id, PreviewRow { new, from: f.path.clone(), to, problem: None });
        }

        // Validation (Windows rules when running on Windows).
        let problems = check_targets(&mut rows, &order, cfg!(windows), |p| p.exists());
        let changes = rows.values().filter(|r| r.from != r.to && r.problem.is_none()).count();
        Preview { rows, error, changes, problems }
    }

    pub fn update(&mut self, msg: Msg, files: &mut [AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        if !matches!(msg, Msg::RequestRename | Msg::Confirm | Msg::Cancel) {
            self.confirm = false;
        }
        match msg {
            Msg::Rule(r) => self.rule.update(r),
            Msg::Clear => {
                self.rule = RenameRule::default();
                self.status = None;
            }
            Msg::RequestRename => {
                let p = self.preview(files, selected);
                if p.changes > 0 && p.problems.is_empty() && p.error.is_none() {
                    self.confirm = true;
                    self.status = None;
                }
            }
            Msg::Cancel => self.confirm = false,
            Msg::Confirm => {
                self.confirm = false;
                let p = self.preview(files, selected);
                if !p.problems.is_empty() || p.error.is_some() {
                    self.status = Some(Err("Fix the highlighted problems first.".into()));
                    return Task::none();
                }
                let pairs: Vec<(PathBuf, PathBuf)> = crate::targets(files, selected)
                    .iter()
                    .filter_map(|f| p.rows.get(&f.id))
                    .filter(|r| r.from != r.to)
                    .map(|r| (r.from.clone(), r.to.clone()))
                    .collect();
                let (done, errors) = rename_batch(&pairs);
                apply_paths(files, &done);
                self.undo = done.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
                self.status = Some(summarize("Renamed", done.len(), &errors));
            }
            Msg::Undo => {
                let pairs = std::mem::take(&mut self.undo);
                let (done, errors) = rename_batch(&pairs);
                apply_paths(files, &done);
                self.status = Some(summarize("Restored", done.len(), &errors));
            }
        }
        Task::none()
    }

    pub fn table<'a>(&'a self, files: &'a [AudioFile], selected: &HashSet<u64>) -> TableSpec<'a> {
        let preview = self.preview(files, selected);
        let cells = files
            .iter()
            .map(|f| {
                let cell: Cell<'a> = match preview.rows.get(&f.id) {
                    None => Cell::colored("", TEXT_DIM, 14.0),
                    Some(r) => {
                        let color = if r.problem.is_some() {
                            ERROR
                        } else if r.from != r.to {
                            TEXT
                        } else {
                            TEXT_DIM
                        };
                        let label = match &r.problem {
                            Some(p) => format!("{}  —  {p}", r.new),
                            None => r.new.clone(),
                        };
                        Cell::colored(label, color, 14.0)
                    }
                };
                (f.id, vec![cell])
            })
            .collect();
        TableSpec {
            name_portion: 1,
            columns: vec![Col { title: "New name", portion: 1, sort: None }],
            cells,
            rows: None,
        }
    }

    pub fn view<'a>(&'a self, files: &'a [AudioFile], selected: &HashSet<u64>) -> Element<'a, Message> {
        let preview = self.preview(files, selected);
        let (top, panel) = self.rule.view(rule_msg, true, crate::target_label(files, selected), None);

        // Bottom bar.
        let status = if let Some(e) = &preview.error {
            Some(Err(e.clone()))
        } else if !preview.problems.is_empty() {
            Some(Err(format!(
                "{} problem(s): {}",
                preview.problems.len(),
                preview.problems.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
            )))
        } else {
            self.status.clone()
        };
        let can_rename = preview.changes > 0 && preview.problems.is_empty() && preview.error.is_none();
        let buttons: Vec<Element<'a, Message>> = if self.confirm {
            vec![
                text(format!("Rename {} file(s)?", preview.changes)).size(14).color(TEXT).into(),
                style::push_button("Cancel", Some(m(Msg::Cancel))).into(),
                style::push_button("Confirm", Some(m(Msg::Confirm))).style(style::button_primary).into(),
            ]
        } else {
            let mut b: Vec<Element<'a, Message>> = Vec::new();
            if !self.undo.is_empty() {
                b.push(style::push_button("Undo Rename", Some(m(Msg::Undo))).into());
            }
            b.push(style::push_button("Clear", Some(m(Msg::Clear))).into());
            b.push(style::push_button("Rename", can_rename.then_some(m(Msg::RequestRename))).into());
            b
        };
        let bar = status_bar(status, buttons);

        column![top, panel, bar].spacing(12).into()
    }
}

fn status_bar<'a>(status: Option<Result<String, String>>, buttons: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut r = row![].spacing(10).align_y(Alignment::Center);
    r = r.push(match status {
        Some(Ok(s)) => text(s).size(13).color(style::OK).width(Length::Fill),
        Some(Err(s)) => text(s).size(13).color(ERROR).width(Length::Fill),
        None => text("").width(Length::Fill),
    });
    for b in buttons {
        r = r.push(b);
    }
    container(r).padding(iced::Padding { top: 18.0, ..iced::Padding::ZERO }).into()
}

/// Flags rename targets that can't be used. `windows` applies Windows rules:
/// forbidden characters and reserved names, and case-insensitive comparison,
/// so `book.mp3` → `Book.mp3` is allowed and two targets that differ only in
/// case count as duplicates. Returns the problems as "name: reason" lines.
fn check_targets(
    rows: &mut HashMap<u64, PreviewRow>,
    order: &[u64],
    windows: bool,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Vec<String> {
    let key = |p: &std::path::Path| {
        let s = p.to_string_lossy();
        if windows { s.to_lowercase() } else { s.into_owned() }
    };
    let sources: HashSet<String> = rows.values().map(|r| key(&r.from)).collect();
    let mut target_count: HashMap<String, usize> = HashMap::new();
    for r in rows.values() {
        *target_count.entry(key(&r.to)).or_default() += 1;
    }
    let mut problems = Vec::new();
    for id in order {
        let r = rows.get_mut(id).unwrap();
        r.problem = if r.new.trim().is_empty() || r.new == "." || r.new == ".." {
            Some("empty name".into())
        } else if r.new.contains('/') || r.new.contains('\0') {
            Some("contains “/”".into())
        } else if let Some(reason) = windows.then(|| crate::platform::windows_name_problem(&r.new)).flatten() {
            Some(reason.into())
        } else if target_count.get(&key(&r.to)).copied().unwrap_or(0) > 1 {
            Some("duplicate name".into())
        } else if r.from != r.to && exists(&r.to) && !sources.contains(&key(&r.to)) {
            Some("a file with this name exists".into())
        } else {
            None
        };
        if let Some(p) = &r.problem {
            problems.push(format!("{}: {p}", r.new));
        }
    }
    problems
}

/// Renames in two phases (source → temp → target) so swaps and chains work.
fn rename_batch(pairs: &[(PathBuf, PathBuf)]) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    let mut errors = Vec::new();
    let mut staged = Vec::new();
    for (i, (from, to)) in pairs.iter().enumerate() {
        let tmp = from.with_file_name(format!(".abmt-rename-{}-{i}", std::process::id()));
        match std::fs::rename(from, &tmp) {
            Ok(()) => staged.push((from.clone(), tmp, to.clone())),
            Err(e) => errors.push(format!("{}: {e}", from.display())),
        }
    }
    let mut done = Vec::new();
    for (from, tmp, to) in staged {
        if to.exists() {
            let _ = std::fs::rename(&tmp, &from);
            errors.push(format!("{}: target already exists", to.display()));
            continue;
        }
        match std::fs::rename(&tmp, &to) {
            Ok(()) => done.push((from, to)),
            Err(e) => {
                let _ = std::fs::rename(&tmp, &from);
                errors.push(format!("{}: {e}", to.display()));
            }
        }
    }
    (done, errors)
}

fn apply_paths(files: &mut [AudioFile], done: &[(PathBuf, PathBuf)]) {
    let map: HashMap<&PathBuf, &PathBuf> = done.iter().map(|(a, b)| (a, b)).collect();
    for f in files.iter_mut() {
        if let Some(new) = map.get(&f.path) {
            f.path = (*new).clone();
        }
    }
}

fn summarize(verb: &str, n: usize, errors: &[String]) -> Result<String, String> {
    if errors.is_empty() {
        Ok(format!("{verb} {n} file(s)."))
    } else {
        Err(format!("{verb} {n} file(s); {} failed: {}", errors.len(), errors.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(pairs: &[(&str, &str)]) -> (HashMap<u64, PreviewRow>, Vec<u64>) {
        let mut rows = HashMap::new();
        let mut order = Vec::new();
        for (i, (from, to)) in pairs.iter().enumerate() {
            let id = i as u64;
            order.push(id);
            let to_path = PathBuf::from("/books").join(to);
            rows.insert(id, PreviewRow { new: to.to_string(), from: PathBuf::from("/books").join(from), to: to_path, problem: None });
        }
        (rows, order)
    }

    #[test]
    fn case_only_rename_is_allowed_on_windows() {
        // On Windows, Book.mp3 "exists" (it's the same file as book.mp3).
        let exists = |p: &std::path::Path| p.to_string_lossy().to_lowercase() == "/books/book.mp3";
        let (mut r, order) = rows(&[("book.mp3", "Book.mp3")]);
        assert!(check_targets(&mut r, &order, true, exists).is_empty());
        // Linux rules treat them as different names; the same check flags it there
        // (on a real Linux disk Book.mp3 wouldn't exist, so it renames fine).
        let (mut r, order) = rows(&[("book.mp3", "Book.mp3")]);
        assert_eq!(check_targets(&mut r, &order, false, exists).len(), 1);
    }

    #[test]
    fn windows_rules_catch_case_duplicates_and_bad_names() {
        let none = |_: &std::path::Path| false;
        let (mut r, order) = rows(&[("a.mp3", "Part.mp3"), ("b.mp3", "PART.mp3")]);
        let p = check_targets(&mut r, &order, true, none);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].contains("duplicate"));
        // Linux: different names, no problem.
        let (mut r, order) = rows(&[("a.mp3", "Part.mp3"), ("b.mp3", "PART.mp3")]);
        assert!(check_targets(&mut r, &order, false, none).is_empty());

        let (mut r, order) = rows(&[("a.mp3", "Part 1: Intro.mp3"), ("b.mp3", "CON.mp3")]);
        let p = check_targets(&mut r, &order, true, none);
        assert!(p[0].contains("“:”") && p[1].contains("reserved"), "{p:?}");
        let (mut r, order) = rows(&[("a.mp3", "Part 1: Intro.mp3"), ("b.mp3", "CON.mp3")]);
        assert!(check_targets(&mut r, &order, false, none).is_empty(), "allowed on Linux");
    }

    #[test]
    fn swap_via_batch() {
        let dir = std::env::temp_dir().join(format!("abmt-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.mp3"), dir.join("b.mp3"));
        std::fs::write(&a, "A").unwrap();
        std::fs::write(&b, "B").unwrap();
        let (done, errs) = rename_batch(&[(a.clone(), b.clone()), (b.clone(), a.clone())]);
        assert!(errs.is_empty());
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "B");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
