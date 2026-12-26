//! Which of Twitch's servers is the best one from here. YouTube's and Kick's addresses lead to the nearest by themselves.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use rusty_core::rtmp::Address;
use rusty_win::web::Request;

use super::{Accounts, clean, read};

/// A server that takes longer is not the best one.
const PATIENCE: Duration = Duration::from_millis(1000);
/// For how long it is taken to be the same one.
const FRESH: Duration = Duration::from_secs(600);
/// Twitch's own way to one of them can lead around one that is full: it is taken even if it is that much slower.
const FAVOUR: Duration = Duration::from_millis(5);

#[derive(Clone, PartialEq, Debug)]
pub struct Server {
    pub name: String,
    pub address: String,
    /// How long it took to reach it.
    pub time: Duration,
}

#[derive(Default)]
pub(super) struct Near {
    looked: Option<Instant>,
    busy: bool,
    all: Vec<Server>,
}

/// How long it takes to connect to a server, the quicker of two times: the first can be held up by other things.
pub(super) fn reach(address: &Address) -> Option<Duration> {
    let to = (address.host.as_str(), address.port).to_socket_addrs().ok()?.next()?;
    let once = |_| {
        let since = Instant::now();
        TcpStream::connect_timeout(&to, PATIENCE).ok().map(|_| since.elapsed())
    };
    (0..2).filter_map(once).min()
}

impl Accounts {
    /// Twitch's servers that answer, the best one first. Looks for them now and then, without anyone waiting.
    pub fn servers(self: &Arc<Self>) -> Vec<Server> {
        let mut near = self.near.lock().unwrap();
        if !near.busy && near.looked.is_none_or(|at| at.elapsed() > FRESH) {
            near.busy = true;
            let this = self.clone();
            thread::spawn(move || this.look());
        }
        near.all.clone()
    }

    fn look(&self) {
        let all = self.measure();
        let mut near = self.near.lock().unwrap();
        (near.busy, near.looked) = (false, Some(Instant::now()));
        if !all.is_empty() {
            near.all = all;
        }
    }

    /// The best one now. Nothing if that cannot be found out.
    pub(super) fn nearest(&self) -> Option<Address> {
        let fresh = |near: &Near| near.looked.is_some_and(|at| at.elapsed() < FRESH) && !near.all.is_empty();
        if !fresh(&self.near.lock().unwrap()) {
            self.look();
        }
        let near = self.near.lock().unwrap();
        Address::parse(&near.all.first()?.address)
    }

    fn measure(&self) -> Vec<Server> {
        let Ok(given) = self.web.ask(&Request::get("https://ingest.twitch.tv/ingests")).map_err(super::Trouble::Unreachable).and_then(|a| read(&a)) else { return Vec::new() };
        let (tell, told) = channel();
        for (n, one) in given["ingests"].as_array().into_iter().flatten().enumerate() {
            let Some(url) = one["url_template_secure"].as_str().and_then(|url| url.strip_suffix("/{stream_key}")) else { continue };
            // The key goes there: only to Twitch's own, and only encrypted.
            let Some(address) = Address::parse(url).filter(|a| a.encrypted && [".live-video.net", ".twitch.tv"].iter().any(|own| a.host.ends_with(own))) else { continue };
            let server = Server { name: clean(one["name"].as_str().unwrap_or(&address.host), 60), address: url.into(), time: Duration::ZERO };
            let (web, tell) = (self.web.clone(), tell.clone());
            thread::spawn(move || _ = web.reach(&address).map(|time| tell.send((n > 0, Server { time, ..server }))));
        }
        drop(tell);
        let until = Instant::now() + 2 * PATIENCE + Duration::from_millis(500);
        let mut all: Vec<(bool, Server)> = std::iter::from_fn(|| told.recv_timeout(until.saturating_duration_since(Instant::now())).ok()).collect();
        // Twitch names its own way first.
        all.sort_by_key(|(other, server)| if *other { server.time + FAVOUR } else { server.time });
        all.into_iter().map(|(_, server)| server).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn only_a_server_that_answers_can_be_reached() {
        let here = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = |port: u16| Address { encrypted: true, host: "127.0.0.1".into(), port, app: "app".into() };
        assert!(reach(&address(here.local_addr().unwrap().port())).unwrap() < PATIENCE);
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(reach(&address(gone)), None);
    }

    #[test]
    #[ignore = "needs the internet"]
    fn twitch_has_a_nearest_server() {
        let accounts = Accounts::open(std::env::temp_dir().join("rustyobs-none.dat"), Arc::new(super::super::Internet), &mut Vec::new());
        let since = Instant::now();
        let all = accounts.measure();
        println!("{all:#?} after {:?}", since.elapsed());
        assert!(all.len() > 5 && since.elapsed() < Duration::from_secs(6));
    }
}
