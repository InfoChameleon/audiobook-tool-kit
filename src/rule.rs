//! The find/replace + prefix/suffix rule shared by the File Rename and Edit
//! Chapters tabs: wildcards or PCRE-style regex, case sensitivity, and %n
//! enumeration with a start number and increment.

use std::fmt;

use fancy_regex::{NoExpand, Regex};
use iced::widget::{column, container, horizontal_space, row, text};
use iced::{Alignment, Element, Length};

use crate::style;
use crate::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Replace,
    PrefixSuffix,
}

impl Mode {
    pub const ALL: &'static [Mode] = &[Mode::Replace, Mode::PrefixSuffix];
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Mode::Replace => "Replace",
            Mode::PrefixSuffix => "Prefix / Suffix",
        })
    }
}

/// Which part of a file name the rule touches (file names only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Entire,
    NameOnly,
    ExtensionOnly,
}

impl Scope {
    pub const ALL: &'static [Scope] = &[Scope::Entire, Scope::NameOnly, Scope::ExtensionOnly];
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Scope::Entire => "Entire filename",
            Scope::NameOnly => "Name only",
            Scope::ExtensionOnly => "Extension only",
        })
    }
}

#[derive(Debug, Clone)]
pub enum RuleMsg {
    Mode(Mode),
    Scope(Scope),
    Find(String),
    Replace(String),
    Prefix(String),
    Suffix(String),
    UseRegex(bool),
    CaseSensitive(bool),
    Start(String),
    StartStep(i64),
    Increment(String),
    IncrementStep(i64),
}

#[derive(Debug, Clone)]
pub struct RenameRule {
    pub mode: Mode,
    pub scope: Scope,
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub use_regex: bool,
    pub case_sensitive: bool,
    pub start: String,
    pub increment: String,
}

impl Default for RenameRule {
    fn default() -> Self {
        Self {
            mode: Mode::Replace,
            scope: Scope::Entire,
            find: String::new(),
            replace: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            use_regex: false,
            case_sensitive: false,
            start: "1".into(),
            increment: "1".into(),
        }
    }
}

/// Expands %n, %0n, %00n… (number zero-padded to 1, 2, 3… digits) and %% → %.
pub fn enumerate(template: &str, n: i64) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        let mut zeros = 0;
        let mut lookahead = chars.clone();
        while lookahead.peek() == Some(&'0') {
            lookahead.next();
            zeros += 1;
        }
        if lookahead.peek() == Some(&'n') {
            lookahead.next();
            chars = lookahead;
            out.push_str(&format!("{:0width$}", n, width = zeros + 1));
        } else {
            out.push('%');
        }
    }
    out
}

/// Turns a wildcard pattern (`*` any run, `?` any one character) into a regex.
pub fn wildcard_to_regex(pattern: &str) -> String {
    let mut out = String::new();
    for c in pattern.chars() {
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            c => out.push_str(&fancy_regex::escape(&c.to_string())),
        }
    }
    out
}

/// PCRE-style replacement: accepts `\1` as well as `$1` / `${name}`.
pub fn pcre_replacement(rep: &str) -> String {
    let mut out = String::with_capacity(rep.len());
    let mut chars = rep.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek().copied() {
                Some(d) if d.is_ascii_digit() => {
                    let mut num = String::new();
                    while let Some(d) = chars.peek().copied().filter(|d| d.is_ascii_digit()) {
                        num.push(d);
                        chars.next();
                    }
                    out.push_str(&format!("${{{num}}}"));
                }
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                }
                Some('$') => {
                    chars.next();
                    out.push_str("$$");
                }
                _ => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

impl RenameRule {
    /// The %n value for the `i`-th target.
    pub fn number_at(&self, i: usize) -> i64 {
        let start: i64 = self.start.trim().parse().unwrap_or(1);
        let inc: i64 = self.increment.trim().parse().unwrap_or(1);
        start + inc * i as i64
    }

    /// `None` when the rule has nothing to match (Prefix/Suffix, or an empty Find).
    pub fn build_regex(&self) -> Result<Option<Regex>, String> {
        if self.mode != Mode::Replace || self.find.is_empty() {
            return Ok(None);
        }
        let body = if self.use_regex { self.find.clone() } else { wildcard_to_regex(&self.find) };
        let src = if self.case_sensitive { body } else { format!("(?i){body}") };
        Regex::new(&src).map(Some).map_err(|e| e.to_string())
    }

    /// Applies the rule to a whole string (chapter titles, or one part of a name).
    pub fn transform(&self, part: &str, re: Option<&Regex>, n: i64) -> Result<String, String> {
        match self.mode {
            Mode::Replace => {
                let Some(re) = re else { return Ok(part.to_string()) };
                let rep = enumerate(&self.replace, n);
                let out = if self.use_regex {
                    re.try_replacen(part, 0, pcre_replacement(&rep).as_str())
                } else {
                    re.try_replacen(part, 0, NoExpand(&rep))
                };
                out.map(|c| c.into_owned()).map_err(|e| e.to_string())
            }
            Mode::PrefixSuffix => {
                Ok(format!("{}{}{}", enumerate(&self.prefix, n), part, enumerate(&self.suffix, n)))
            }
        }
    }

    /// Applies the rule to a file name, honouring the scope (entire / name / extension).
    pub fn new_name(&self, name: &str, re: Option<&Regex>, n: i64) -> Result<String, String> {
        match self.scope {
            Scope::Entire => self.transform(name, re, n),
            Scope::NameOnly => {
                let (stem, ext) = split_ext(name);
                let stem = self.transform(stem, re, n)?;
                Ok(if ext.is_empty() { stem } else { format!("{stem}.{ext}") })
            }
            Scope::ExtensionOnly => {
                let (stem, ext) = split_ext(name);
                if ext.is_empty() {
                    return Ok(name.to_string());
                }
                Ok(format!("{stem}.{}", self.transform(ext, re, n)?))
            }
        }
    }

    pub fn update(&mut self, msg: RuleMsg) {
        let step = |s: &str, d: i64, min: i64| (s.trim().parse::<i64>().unwrap_or(min) + d).max(min).to_string();
        let digits = |s: &str| s.is_empty() || s.chars().all(|c| c.is_ascii_digit());
        match msg {
            RuleMsg::Mode(v) => self.mode = v,
            RuleMsg::Scope(v) => self.scope = v,
            RuleMsg::Find(s) => self.find = s,
            RuleMsg::Replace(s) => self.replace = s,
            RuleMsg::Prefix(s) => self.prefix = s,
            RuleMsg::Suffix(s) => self.suffix = s,
            RuleMsg::UseRegex(b) => self.use_regex = b,
            RuleMsg::CaseSensitive(b) => self.case_sensitive = b,
            RuleMsg::Start(s) => {
                if digits(&s) {
                    self.start = s;
                }
            }
            RuleMsg::StartStep(d) => self.start = step(&self.start, d, 0),
            RuleMsg::Increment(s) => {
                if digits(&s) {
                    self.increment = s;
                }
            }
            RuleMsg::IncrementStep(d) => self.increment = step(&self.increment, d, 1),
        }
    }

    /// The mode row (with the scope picker when `show_scope`) and the options panel.
    pub fn view<'a>(
        &'a self,
        wrap: fn(RuleMsg) -> Message,
        show_scope: bool,
        applies_to: String,
        right_of_mode: Option<Element<'a, Message>>,
    ) -> (Element<'a, Message>, Element<'a, Message>) {
        const LW: f32 = 96.0;
        let mut top = row![style::pick(Mode::ALL, Some(self.mode), move |v| wrap(RuleMsg::Mode(v))).width(Length::Fixed(160.0))]
            .spacing(12)
            .align_y(Alignment::Center);
        if let Some(extra) = right_of_mode {
            top = top.push(extra);
        }
        top = top.push(horizontal_space());
        if show_scope {
            top = top.push(style::pick(Scope::ALL, Some(self.scope), move |v| wrap(RuleMsg::Scope(v))).width(Length::Fixed(160.0)));
        }

        let side = |w: Element<'a, Message>| container(w).width(Length::Fixed(170.0));
        let fields: Element<'a, Message> = match self.mode {
            Mode::Replace => {
                let (find_ph, rep_ph) = if self.use_regex {
                    (
                        "Enter a regular expression (PCRE syntax: lookaround, \\1 backreferences…)",
                        "Use $1, ${name} or \\1 for groups; %n, %0n, %00n, etc. to enumerate.",
                    )
                } else {
                    ("Enter a search string; wildcards ? and * are supported.", "Use %n, %0n, %00n, etc. to enumerate.")
                };
                column![
                    row![
                        style::form_row("Find:", LW, style::input(find_ph, &self.find, Some(move |s| wrap(RuleMsg::Find(s))))),
                        side(style::check("Regular expression", self.use_regex, Some(move |b| wrap(RuleMsg::UseRegex(b)))).into()),
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                    row![
                        style::form_row("Replace:", LW, style::input(rep_ph, &self.replace, Some(move |s| wrap(RuleMsg::Replace(s))))),
                        side(style::check("Case sensitive", self.case_sensitive, Some(move |b| wrap(RuleMsg::CaseSensitive(b)))).into()),
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                ]
                .spacing(12)
                .into()
            }
            Mode::PrefixSuffix => column![
                row![
                    style::form_row(
                        "Prefix:",
                        LW,
                        style::input("Text to add before. Use %n, %0n, %00n, etc. to enumerate.", &self.prefix, Some(move |s| wrap(RuleMsg::Prefix(s))))
                    ),
                    side(text("").into()),
                ]
                .spacing(16),
                row![
                    style::form_row(
                        "Suffix:",
                        LW,
                        style::input("Text to add after. Use %n, %0n, %00n, etc. to enumerate.", &self.suffix, Some(move |s| wrap(RuleMsg::Suffix(s))))
                    ),
                    side(text("").into()),
                ]
                .spacing(16),
            ]
            .spacing(12)
            .into(),
        };

        let start: i64 = self.start.trim().parse().unwrap_or(1);
        let inc: i64 = self.increment.trim().parse().unwrap_or(1);
        let numbering = row![
            style::form_row(
                "Start number:",
                LW,
                style::spin_box(
                    &self.start,
                    move |s| wrap(RuleMsg::Start(s)),
                    (start > 0).then_some(wrap(RuleMsg::StartStep(-1))),
                    Some(wrap(RuleMsg::StartStep(1)))
                )
            ),
            style::label("Increment:"),
            style::spin_box(
                &self.increment,
                move |s| wrap(RuleMsg::Increment(s)),
                (inc > 1).then_some(wrap(RuleMsg::IncrementStep(-1))),
                Some(wrap(RuleMsg::IncrementStep(1)))
            ),
            horizontal_space(),
            style::dim(format!("Applies to: {applies_to}")),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let panel = container(column![fields, numbering].spacing(12))
            .padding([14, 12])
            .width(Length::Fill)
            .style(style::group_box);
        (top.into(), panel.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rename(rule: &RenameRule, name: &str, i: usize) -> String {
        let re = rule.build_regex().unwrap();
        rule.new_name(name, re.as_ref(), rule.number_at(i)).unwrap()
    }

    #[test]
    fn enumeration_tokens() {
        assert_eq!(enumerate("%n-%0n-%00n-%%n", 7), "7-07-007-%n");
        assert_eq!(enumerate("100%", 1), "100%");
    }

    #[test]
    fn wildcard_replace_is_case_insensitive_by_default() {
        let mut s = RenameRule::default();
        s.find = "CHAPTER ??".into();
        s.replace = "Part %0n".into();
        s.scope = Scope::NameOnly;
        assert_eq!(rename(&s, "chapter 12 intro.mp3", 0), "Part 01 intro.mp3");
        s.case_sensitive = true;
        assert_eq!(rename(&s, "chapter 12 intro.mp3", 0), "chapter 12 intro.mp3");
    }

    #[test]
    fn wildcard_literals_are_escaped() {
        let mut s = RenameRule::default();
        s.find = "(1).".into();
        s.replace = ".".into();
        assert_eq!(rename(&s, "book (1).mp3", 0), "book .mp3");
    }

    #[test]
    fn pcre_regex_with_lookahead_and_backslash_groups() {
        let mut s = RenameRule::default();
        s.use_regex = true;
        s.scope = Scope::NameOnly;
        s.find = r"^(\d+)\s*-\s*(?=\w)(.*)$".into();
        s.replace = r"\2 (%00n)".into();
        s.start = "5".into();
        s.increment = "5".into();
        assert_eq!(rename(&s, "07 - Intro.flac", 2), "Intro (015).flac");
    }

    #[test]
    fn regex_backreference_in_pattern() {
        let mut s = RenameRule::default();
        s.use_regex = true;
        s.find = r"(\w)\1".into();
        s.replace = "$1".into();
        assert_eq!(rename(&s, "bookk", 0), "bok");
    }

    #[test]
    fn prefix_suffix_with_scope() {
        let mut s = RenameRule::default();
        s.mode = Mode::PrefixSuffix;
        s.scope = Scope::NameOnly;
        s.prefix = "%0n - ".into();
        s.suffix = " (abridged)".into();
        assert_eq!(rename(&s, "Book.m4b", 2), "03 - Book (abridged).m4b");
    }

    #[test]
    fn extension_scope() {
        let mut s = RenameRule::default();
        s.scope = Scope::ExtensionOnly;
        s.find = "m4a".into();
        s.replace = "m4b".into();
        assert_eq!(rename(&s, "book.m4a.m4a", 0), "book.m4a.m4b");
    }

    #[test]
    fn whole_string_transform_for_chapter_titles() {
        let mut s = RenameRule::default();
        s.use_regex = true;
        s.find = r"^Chapter (\d+)$".into();
        s.replace = r"Part \1".into();
        let re = s.build_regex().unwrap();
        // Scope is ignored by transform(): chapter titles are not file names.
        assert_eq!(s.transform("Chapter 7", re.as_ref(), 1).unwrap(), "Part 7");
        assert_eq!(s.transform("Intro.part", re.as_ref(), 1).unwrap(), "Intro.part");
    }
}
