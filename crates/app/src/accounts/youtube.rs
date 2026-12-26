//! Going live at YouTube: <https://developers.google.com/youtube/v3/live/docs>. A stream there is only seen in a
//! broadcast, which has a title and is for some people or for all.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use umbercast_win::web::{Request, query};

use super::{Accounts, Trouble, clean, text};
use crate::settings::{Platform, Privacy};

/// What the stream is called at YouTube that Umbercast uses each time.
const NAME: &str = "Umbercast";

pub(super) struct Way {
    pub server: String,
    pub key: String,
    /// The broadcast that was made for it, if none was waiting.
    pub made: Option<String>,
}

fn address(what: &str, pairs: &[(&str, &str)]) -> String {
    format!("https://youtube.googleapis.com/youtube/v3/{what}?{}", query(pairs))
}

impl Accounts {
    pub fn youtube(&self, what: &str, pairs: &[(&str, &str)]) -> Result<Value, Trouble> {
        self.ask(Platform::YouTube, Request::get(address(what, pairs)))
    }

    pub fn tell_youtube(&self, what: &str, pairs: &[(&str, &str)], body: &Value) -> Result<Value, Trouble> {
        self.ask(Platform::YouTube, Request::post(address(what, pairs)).json(body.to_string()))
    }
}

/// A broadcast that begins when the stream arrives and ends when it is over.
pub(super) fn begin(accounts: &Accounts, title: &str, privacy: Privacy) -> Result<Way, Trouble> {
    let listed = accounts.youtube("liveStreams", &[("part", "id,snippet,cdn"), ("mine", "true"), ("maxResults", "50")])?;
    let ours = |s: &&Value| s["snippet"]["title"] == NAME && s["cdn"]["ingestionType"] == "rtmp";
    let stream = match listed["items"].as_array().into_iter().flatten().find(ours) {
        Some(stream) => stream.clone(),
        None => {
            let new = json!({
                "snippet": { "title": NAME },
                "cdn": { "ingestionType": "rtmp", "resolution": "variable", "frameRate": "variable" },
                "contentDetails": { "isReusable": true },
            });
            accounts.tell_youtube("liveStreams", &[("part", "id,snippet,cdn,contentDetails")], &new)?
        }
    };
    let to = &stream["cdn"]["ingestionInfo"];
    let (server, key, id) = (text(&to["rtmpsIngestionAddress"])?, text(&to["streamName"])?, text(&stream["id"])?);
    // One from an earlier start that came to nothing.
    let left = accounts.kept.lock().unwrap().broadcast.clone();
    if let Some(left) = left {
        take_back(accounts, &left)?;
    }
    // One that is live with this stream goes on, and one that the user has made at YouTube for it is what they want.
    for status in ["active", "upcoming"] {
        if broadcasts(accounts, status)?.iter().any(|b| b["contentDetails"]["boundStreamId"] == *id) {
            return Ok(Way { server, key, made: None });
        }
    }
    // YouTube takes neither longer ones nor these two signs.
    let title = clean(&title.replace(['<', '>'], ""), 100);
    let new = json!({
        "snippet": { "title": if title.is_empty() { "Live" } else { &title }, "scheduledStartTime": soon() },
        "status": { "privacyStatus": privacy },
        "contentDetails": { "enableAutoStart": true, "enableAutoStop": true, "monitorStream": { "enableMonitorStream": false } },
    });
    let made = text(&accounts.tell_youtube("liveBroadcasts", &[("part", "id,snippet,status,contentDetails")], &new)?["id"])?;
    _ = accounts.change(|kept| kept.broadcast = Some(made.clone()));
    if let Err(e) = accounts.ask(Platform::YouTube, Request::post(address("liveBroadcasts/bind", &[("id", &made), ("streamId", &id), ("part", "id")]))) {
        _ = take_back(accounts, &made);
        return Err(e);
    }
    Ok(Way { server, key, made: Some(made) })
}

fn broadcasts(accounts: &Accounts, status: &str) -> Result<Vec<Value>, Trouble> {
    let given = accounts.youtube("liveBroadcasts", &[("part", "id,snippet,contentDetails"), ("broadcastStatus", status), ("maxResults", "50")])?;
    Ok(given["items"].as_array().cloned().unwrap_or_default())
}

/// The chat of the broadcast that is live.
pub fn chat(accounts: &Accounts) -> Result<Option<String>, Trouble> {
    Ok(broadcasts(accounts, "active")?.iter().find_map(|b| text(&b["snippet"]["liveChatId"]).ok()))
}

/// Deletes a broadcast that was made here, if it has not begun: of one that has, the video would be gone too.
pub(super) fn take_back(accounts: &Accounts, made: &str) -> Result<(), Trouble> {
    if broadcasts(accounts, "upcoming")?.iter().any(|b| b["id"] == made) {
        match accounts.ask(Platform::YouTube, Request { method: "DELETE", url: address("liveBroadcasts", &[("id", made)]), ..Request::default() }) {
            Ok(_) | Err(Trouble::Refused(404, _)) => {}
            Err(e) => return Err(e),
        }
    }
    _ = accounts.change(|kept| _ = kept.broadcast.take_if(|b| b == made));
    Ok(())
}

/// In a minute, as YouTube writes times: it takes none that has passed.
fn soon() -> String {
    written(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() + 60)
}

/// A time in seconds since 1970, by the calendar of <https://howardhinnant.github.io/date_algorithms.html#civil_from_days>.
fn written(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400 + 719_468, seconds % 86_400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (day, month) = (day - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    let year = year + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::written;

    #[test]
    fn times_are_as_the_calendar_says() {
        for (seconds, time) in [(0, "1970-01-01T00:00:00Z"), (951_782_399, "2000-02-28T23:59:59Z"), (951_782_400, "2000-02-29T00:00:00Z"), (1_767_225_599, "2025-12-31T23:59:59Z"), (4_107_542_400, "2100-03-01T00:00:00Z")] {
            assert_eq!(written(seconds), time);
        }
    }
}
