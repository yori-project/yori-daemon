use super::*;
use crate::log::Log;
use crate::terminal::{FirstScreen, InHolder, Place, new_screen};
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use yori_proto::Port;

/// A terminal in no holder: enough to be told its ports.
fn terminal() -> Arc<Terminal> {
    let place = Place { session: 1, session_name: "api".into(), id: 9, number: 1, name: None };
    let screen = new_screen(80, 24).unwrap();
    Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: crate::link::Link::ended(), id: 1 },
        FirstScreen { screen, applied: 0, approximate: None },
    )
}

/// Lookups that answer `answers` in turn, then nothing.
fn answering(answers: Vec<std::io::Result<Vec<Held>>>) -> Arc<Lookups> {
    let answers = Mutex::new(VecDeque::from(answers));
    let find = move |_: &Processes| answers.lock().unwrap().pop_front().unwrap_or(Ok(Vec::new()));
    Arc::new(Lookups::finding(Log::to(|_| {}), Box::new(find)))
}

/// A process standing in for a server, ended when dropped.
struct Server(std::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn until(what: &str, holds: impl Fn() -> bool) {
    let waited = tokio::time::timeout(Duration::from_secs(5), async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    waited.await.unwrap_or_else(|_| panic!("{what}"));
}

#[tokio::test]
async fn a_failed_lookup_keeps_what_was_told_and_the_end_watched() {
    let mut server = Server(Command::new("sleep").arg("30").stdin(Stdio::null()).spawn().unwrap());
    let port = Port { port: 5173, address: std::net::Ipv4Addr::LOCALHOST.into() };
    let held = Held { port, pid: server.0.id() };
    let failed = Err(std::io::Error::other("the kernel's socket diagnostics stopped"));
    let lookups = answering(vec![Ok(vec![held]), failed, Ok(Vec::new())]);
    let t = terminal();
    t.watch_ports(Processes::Token("unused".into()), lookups.clone(), Why::Taken);
    until("its port told", || t.ports() == [port]).await;

    // Output: the next lookup fails, and tells nothing.
    t.output(0, b"ready\r\n");
    until("the failed lookup", || lookups.count() == 2).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(t.ports(), [port], "a failure told as no ports");

    // Its server ending is still heard: looked at again, and gone.
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    until("its end heard and its port gone", || lookups.count() == 3 && t.ports().is_empty()).await;
}
