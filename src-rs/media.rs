//! `playerctl` watcher thread. Port of `src/media.c`.

use crate::model::{UpdateMsg, MEDIA_IDLE_DELAY_S, MEDIA_RESTART_DELAY_S};
use crate::state::Shared;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub fn media_thread_func(shared: Arc<Shared>) {
    while !shared.shutdown.load(Ordering::SeqCst) {
        let child = Command::new("sh")
            .arg("-c")
            .arg("playerctl -F metadata --format '{{status}}::{{title}}::{{artist}}' 2>/dev/null")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();

        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                eprintln!("media: failed to start playerctl: {e}");
                thread::sleep(Duration::from_secs(MEDIA_RESTART_DELAY_S));
                continue;
            }
        };

        if let Some(stdout) = child.stdout.take() {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let Some(sep1) = line.find("::") else { continue };
                let status = &line[..sep1];
                let rest = &line[sep1 + 2..];
                let Some(sep2) = rest.find("::") else { continue };
                let title = &rest[..sep2];
                let artist = &rest[sep2 + 2..];
                let playing = status.contains("Playing");

                {
                    let mut sys = shared.sys();
                    sys.is_playing = playing;
                    sys.media_title = title.to_string();
                    sys.media_artist = artist.to_string();
                }
                shared.request(UpdateMsg::Widgets);
            }
        }

        let _ = child.wait();
        {
            let mut sys = shared.sys();
            sys.is_playing = false;
            sys.media_title.clear();
            sys.media_artist.clear();
        }
        shared.request(UpdateMsg::Widgets);
        thread::sleep(Duration::from_secs(MEDIA_IDLE_DELAY_S));
    }
}
