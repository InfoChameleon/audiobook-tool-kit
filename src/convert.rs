//! Convert tab: each target file becomes its own .m4b.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use iced::task::Handle;
use iced::widget::{column, container, horizontal_space, progress_bar, row, text, Column};
use iced::{Alignment, Element, Length, Task};

use crate::media::{self, Bitrate, Channels, ConvertJob, JobEvent, SampleRate};
use crate::style::{self, ERROR, TEXT, TEXT_DIM};
use crate::{cell_text, AudioFile, Cell, Col, Message, SortKey, TableSpec};

const PARALLEL: &[u8] = &[1, 2, 3, 4, 6, 8];

#[derive(Debug, Clone)]
pub enum Msg {
    Bitrate(Bitrate),
    Channels(Channels),
    SampleRate(SampleRate),
    Parallel(u8),
    PickDir,
    DirPicked(Option<PathBuf>),
    UseSourceDir,
    Overwrite(bool),
    KeepCover(bool),
    Start,
    CancelAll,
    Clear,
    AddOutputsToList,
    Event(u64, JobEvent),
}

fn m(msg: Msg) -> Message {
    Message::Convert(msg)
}

#[derive(Debug, Clone)]
enum Status {
    Queued,
    Running(f32),
    Done(PathBuf),
    Failed(String),
    Skipped(String),
    Cancelled,
}

struct Active {
    handle: Handle,
    tmp: PathBuf,
    output: PathBuf,
    custom_tags: Vec<(String, String)>,
    cover: Option<Vec<u8>>,
}

pub struct ConvertState {
    bitrate: Bitrate,
    channels: Channels,
    sample_rate: SampleRate,
    parallel: u8,
    output_dir: Option<PathBuf>,
    overwrite: bool,
    keep_cover: bool,
    queue: VecDeque<u64>,
    active: HashMap<u64, Active>,
    statuses: HashMap<u64, Status>,
}

impl Default for ConvertState {
    fn default() -> Self {
        Self {
            bitrate: Bitrate(64),
            channels: Channels::Auto,
            sample_rate: SampleRate::Auto,
            parallel: 2,
            output_dir: None,
            overwrite: false,
            keep_cover: true,
            queue: VecDeque::new(),
            active: HashMap::new(),
            statuses: HashMap::new(),
        }
    }
}

impl ConvertState {
    pub fn is_running(&self) -> bool {
        !self.active.is_empty() || !self.queue.is_empty()
    }

    fn output_for(&self, f: &AudioFile) -> PathBuf {
        let dir = self
            .output_dir
            .clone()
            .or_else(|| f.path.parent().map(|p| p.to_path_buf()))
            .unwrap_or_default();
        let out = dir.join(format!("{}.m4b", f.stem()));
        if out == f.path {
            dir.join(format!("{} (converted).m4b", f.stem()))
        } else {
            out
        }
    }

    fn count(&self, pred: fn(&Status) -> bool) -> usize {
        self.statuses.values().filter(|s| pred(s)).count()
    }

    pub fn update(&mut self, msg: Msg, files: &[AudioFile], selected: &HashSet<u64>) -> Task<Message> {
        match msg {
            Msg::Bitrate(b) => self.bitrate = b,
            Msg::Channels(c) => self.channels = c,
            Msg::SampleRate(s) => self.sample_rate = s,
            Msg::Parallel(n) => self.parallel = n,
            Msg::PickDir => return Task::perform(crate::pick_directory("Output folder"), |p| m(Msg::DirPicked(p))),
            Msg::DirPicked(p) => {
                if p.is_some() {
                    self.output_dir = p;
                }
            }
            Msg::UseSourceDir => self.output_dir = None,
            Msg::Overwrite(b) => self.overwrite = b,
            Msg::KeepCover(b) => self.keep_cover = b,
            Msg::Clear => {
                if !self.is_running() {
                    self.statuses.clear();
                }
            }
            Msg::Start => {
                if self.is_running() {
                    return Task::none();
                }
                self.statuses.clear();
                for f in crate::targets(files, selected) {
                    self.queue.push_back(f.id);
                    self.statuses.insert(f.id, Status::Queued);
                }
                return self.fill(files);
            }
            Msg::CancelAll => {
                for id in self.queue.drain(..) {
                    self.statuses.insert(id, Status::Cancelled);
                }
                for (id, a) in self.active.drain() {
                    a.handle.abort();
                    let _ = std::fs::remove_file(&a.tmp);
                    self.statuses.insert(id, Status::Cancelled);
                }
            }
            Msg::AddOutputsToList => {
                let outs: Vec<PathBuf> = self
                    .statuses
                    .values()
                    .filter_map(|s| match s {
                        Status::Done(p) => Some(p.clone()),
                        _ => None,
                    })
                    .collect();
                return Task::done(Message::FilesPicked(outs));
            }
            Msg::Event(id, JobEvent::Progress(p)) => {
                if self.active.contains_key(&id) {
                    self.statuses.insert(id, Status::Running(p));
                }
            }
            Msg::Event(id, JobEvent::Finished(result)) => {
                if let Some(a) = self.active.remove(&id) {
                    let result = result
                        .and_then(|()| media::write_mp4_tags(&a.tmp, &a.custom_tags, a.cover.as_deref()))
                        .and_then(|()| {
                            std::fs::rename(&a.tmp, &a.output)
                                .map_err(|e| format!("could not move output into place: {e}"))
                        });
                    let status = match result {
                        Ok(()) => Status::Done(a.output),
                        Err(e) => {
                            let _ = std::fs::remove_file(&a.tmp);
                            Status::Failed(e)
                        }
                    };
                    self.statuses.insert(id, status);
                }
                return self.fill(files);
            }
        }
        Task::none()
    }

    /// Starts queued jobs until the parallelism limit is reached.
    fn fill(&mut self, files: &[AudioFile]) -> Task<Message> {
        let mut tasks = Vec::new();
        while self.active.len() < self.parallel as usize {
            let Some(id) = self.queue.pop_front() else { break };
            let Some(f) = files.iter().find(|f| f.id == id) else {
                self.statuses.insert(id, Status::Skipped("removed from list".into()));
                continue;
            };
            let Some(info) = f.info() else {
                self.statuses.insert(id, Status::Failed("file could not be read".into()));
                continue;
            };
            let output = self.output_for(f);
            if output.exists() && !self.overwrite {
                self.statuses.insert(id, Status::Skipped("output already exists".into()));
                continue;
            }
            let tmp = output.with_file_name(format!(
                ".{}.abmt-part",
                output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ));
            let job = ConvertJob {
                input: &f.path,
                output: &tmp,
                bitrate: self.bitrate,
                channels: self.channels,
                sample_rate: self.sample_rate,
            };
            let cover = if self.keep_cover { info.cover_stream.and_then(|idx| media::extract_cover_blocking(&f.path, idx)) } else { None };
            let args = media::convert_args(&job);
            let custom_tags = media::mp4_custom_tags(&info.tags, &[]);
            let (task, handle) =
                Task::run(media::run_ffmpeg(args, info.duration), move |e| m(Msg::Event(id, e))).abortable();
            self.active.insert(id, Active { handle, tmp, output, custom_tags, cover });
            self.statuses.insert(id, Status::Running(0.0));
            tasks.push(task);
        }
        Task::batch(tasks)
    }

    // -- View ---------------------------------------------------------------

    pub fn table<'a>(&'a self, files: &'a [AudioFile], selected: &HashSet<u64>) -> TableSpec<'a> {
        let targets: HashSet<u64> = crate::targets(files, selected).iter().map(|f| f.id).collect();
        let cells = files
            .iter()
            .map(|f| {
                let format = f.info().map(|p| p.codec.clone()).unwrap_or_default();
                let status: Cell<'a> = match self.statuses.get(&f.id) {
                    None if targets.contains(&f.id) => {
                        Cell::colored(format!("To: {}", self.output_for(f).display()), TEXT_DIM, 13.0)
                    }
                    None => Cell::colored("", TEXT_DIM, 13.0),
                    Some(Status::Queued) => Cell::colored("Queued", TEXT_DIM, 13.0),
                    Some(Status::Running(p)) => Cell::Widget(row![
                        progress_bar(0.0..=1.0, *p).height(8).style(style::progress_style),
                        text(format!("{:.0}%", p * 100.0)).size(13).width(Length::Fixed(40.0)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()),
                    Some(Status::Done(p)) => Cell::colored(format!("Done: {}", p.display()), style::OK, 13.0),
                    Some(Status::Failed(e)) => Cell::colored(format!("Failed: {e}"), ERROR, 13.0),
                    Some(Status::Skipped(e)) => Cell::colored(format!("Skipped: {e}"), style::WARN, 13.0),
                    Some(Status::Cancelled) => Cell::colored("Cancelled", TEXT_DIM, 13.0),
                };
                (
                    f.id,
                    vec![
                        cell_text(format),
                        cell_text(media::fmt_bitrate(f.bitrate())),
                        cell_text(media::fmt_duration(f.duration())),
                        status,
                    ],
                )
            })
            .collect();
        TableSpec {
            name_portion: 30,
            columns: vec![
                Col { title: "Format", portion: 9, sort: Some(SortKey::Format) },
                Col { title: "Bitrate", portion: 10, sort: Some(SortKey::Bitrate) },
                Col { title: "Duration", portion: 9, sort: Some(SortKey::Duration) },
                Col { title: "Output / Status", portion: 42, sort: None },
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
        let n = crate::targets(files, selected).len();
        const LW: f32 = 100.0;

        let top = row![style::dim(format!("Converting: {}", crate::target_label(files, selected))), horizontal_space()]
            .align_y(Alignment::Center)
            .height(Length::Fixed(32.0));

        let col1 = column![
            style::form_row("Bitrate:", LW, style::pick(Bitrate::ALL, Some(self.bitrate), |b| m(Msg::Bitrate(b))).width(Length::Fill)),
            style::form_row("Channels:", LW, style::pick(Channels::ALL, Some(self.channels), |c| m(Msg::Channels(c))).width(Length::Fill)),
            style::form_row("Sample rate:", LW, style::pick(SampleRate::ALL, Some(self.sample_rate), |s| m(Msg::SampleRate(s))).width(Length::Fill)),
            style::form_row("Parallel jobs:", LW, style::pick(PARALLEL, Some(self.parallel), |p| m(Msg::Parallel(p))).width(Length::Fill)),
        ]
        .spacing(12)
        .width(Length::FillPortion(1));

        let dir_text = self.output_dir.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let col2 = column![
            style::form_row(
                "Output folder:",
                LW,
                row![
                    style::input("Same folder as each source file", &dir_text, None::<fn(String) -> Message>),
                    style::push_button("Browse…", (!busy).then_some(m(Msg::PickDir))),
                    style::push_button("Same as Source", (!busy && self.output_dir.is_some()).then_some(m(Msg::UseSourceDir))),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            ),
            style::form_row(
                "",
                LW,
                style::check("Overwrite existing .m4b files", self.overwrite, (!busy).then_some(|b| m(Msg::Overwrite(b))))
            ),
            style::form_row(
                "",
                LW,
                style::check("Keep embedded cover art", self.keep_cover, (!busy).then_some(|b| m(Msg::KeepCover(b))))
            ),
            style::form_row(
                "",
                LW,
                style::dim("AAC audio in an M4B container. Tags and chapters are copied from each source; originals are never modified.")
            ),
        ]
        .spacing(12)
        .width(Length::FillPortion(2));

        let form = row![col1, col2]
            .spacing(28)
            .padding(iced::Padding { top: 0.0, right: 16.0, bottom: 0.0, left: 0.0 });

        let done = self.count(|s| matches!(s, Status::Done(_)));
        let failed = self.count(|s| matches!(s, Status::Failed(_)));
        let skipped = self.count(|s| matches!(s, Status::Skipped(_)));
        let status = if busy {
            text(format!("Converting… {} running · {} queued · {} done", self.active.len(), self.queue.len(), done))
                .size(13)
                .color(TEXT)
        } else if self.statuses.is_empty() {
            text("")
        } else {
            text(format!("{done} converted · {failed} failed · {skipped} skipped"))
                .size(13)
                .color(if failed > 0 { ERROR } else { style::OK })
        };

        let mut bar = row![container(status).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        if busy {
            bar = bar.push(style::push_button("Cancel", Some(m(Msg::CancelAll))));
        } else {
            if done > 0 {
                bar = bar.push(style::push_button("Add Results to List", Some(m(Msg::AddOutputsToList))));
            }
            bar = bar
                .push(style::push_button("Clear", (!self.statuses.is_empty()).then_some(m(Msg::Clear))))
                .push(style::push_button("Convert", (n > 0).then_some(m(Msg::Start))));
        }

        Column::new()
            .push(top)
            .push(form)
            .push(container(bar).padding(iced::Padding { top: 6.0, ..iced::Padding::ZERO }))
            .spacing(16)
            .into()
    }
}
