//! Audio preview through `ffplay` (ships with ffmpeg, so every format the rest
//! of the app handles can be played). Pause/resume suspends and continues the
//! player process; stopping drops the task, which kills it.

use std::path::PathBuf;
use std::process::Stdio;

use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    /// The player process started, with this pid.
    Started(u32),
    /// Playback ended (reached the end, failed, or the player exited).
    Finished(Result<(), String>),
}

/// Plays `path` from `start` seconds, for at most `limit` seconds when given.
pub fn play(path: PathBuf, start: f64, limit: Option<f64>) -> impl Stream<Item = PlayerEvent> {
    iced::stream::channel(4, move |mut tx: mpsc::Sender<PlayerEvent>| async move {
        let mut cmd = Command::new("ffplay");
        cmd.args(["-nodisp", "-autoexit", "-hide_banner", "-loglevel", "error", "-nostats"]);
        if start > 0.05 {
            cmd.arg("-ss").arg(format!("{start:.3}"));
        }
        if let Some(t) = limit {
            cmd.arg("-t").arg(format!("{:.3}", t.max(0.05)));
        }
        let spawned = cmd
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    "Playback needs `ffplay` (part of ffmpeg), which wasn't found on PATH.".to_string()
                } else {
                    format!("Could not start ffplay: {e}")
                };
                let _ = tx.send(PlayerEvent::Finished(Err(msg))).await;
                return;
            }
        };
        if let Some(pid) = child.id() {
            let _ = tx.send(PlayerEvent::Started(pid)).await;
        }
        let mut stderr = String::new();
        if let Some(mut err) = child.stderr.take() {
            let _ = err.read_to_string(&mut stderr).await;
        }
        let last_error = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).last().map(str::to_string);
        let result = match child.wait().await {
            // ffplay exits successfully even when it couldn't open the file
            // ("x.mp3: No such file or directory"), so any error it printed counts.
            Ok(status) if status.success() => last_error.map_or(Ok(()), Err),
            Ok(status) => Err(last_error.unwrap_or_else(|| format!("ffplay exited with {status}"))),
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(PlayerEvent::Finished(result)).await;
    })
}

/// Suspends (`true`) or resumes (`false`) the player process.
pub fn set_paused(pid: u32, paused: bool) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, if paused { libc::SIGSTOP } else { libc::SIGCONT });
    }
    #[cfg(not(unix))]
    let _ = (pid, paused);
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;
    use std::time::{Duration, Instant};

    /// Plays real files through ffplay with SDL's silent "dummy" audio driver and
    /// checks each run reports Started and then Finished. `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn ffplay_runs_always_finish() {
        std::env::set_var("SDL_AUDIODRIVER", "dummy");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test-audio");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let cases: &[(&str, f64, bool)] = &[
                ("moose1.mp3", 0.0, true),
                ("moose2.flac", 3.7, true),
                ("moose3.opus", 0.0, true),
                ("Audiobook.m4b", 8.7, true),
                ("moose1.mp3", 99.0, true),       // seek past the end
                ("does-not-exist.mp3", 0.0, false),
            ];
            for &(name, start, ok) in cases {
                let t = Instant::now();
                let events: Vec<PlayerEvent> = tokio::time::timeout(Duration::from_secs(20), play(dir.join(name), start, None).collect())
                    .await
                    .unwrap_or_else(|_| panic!("{name} from {start}s never finished"));
                let finished = events.iter().find_map(|e| match e { PlayerEvent::Finished(r) => Some(r.clone()), _ => None });
                assert!(matches!(events.first(), Some(PlayerEvent::Started(_))), "{name}: {events:?}");
                match finished {
                    Some(r) => assert_eq!(r.is_ok(), ok, "{name} from {start}s: {r:?}"),
                    None => panic!("{name}: no Finished event: {events:?}"),
                }
                eprintln!("{name:<20} from {start:>5}s -> {:?} in {:?}", events.last().unwrap(), t.elapsed());
            }
            // Chapter-style playback: stops after the limit, well before the file ends.
            for (start, limit) in [(3.0, 2.0), (0.0, 1.0)] {
                let t = Instant::now();
                let events: Vec<PlayerEvent> = play(dir.join("Audiobook.m4b"), start, Some(limit)).collect().await;
                let took = t.elapsed().as_secs_f64();
                assert!(matches!(events.last(), Some(PlayerEvent::Finished(Ok(())))), "{events:?}");
                assert!(took > limit - 0.2 && took < limit + 1.0, "from {start}s for {limit}s took {took:.2}s");
                eprintln!("Audiobook.m4b        {start}s + {limit}s limit -> finished in {took:.2}s");
            }
        });
    }
}
