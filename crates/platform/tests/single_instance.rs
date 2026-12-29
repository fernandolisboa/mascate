use std::io::Write;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use mascate_platform::{Claim, Instance, claim_instance};

fn first(claim: Claim) -> Instance {
    match claim {
        Claim::First(instance) => instance,
        Claim::Running { .. } => panic!("another instance holds the folder"),
    }
}

#[test]
fn a_second_start_asks_the_first_to_show_itself_each_time() {
    let folder = tempfile::tempdir().unwrap();
    let (asked, asks) = mpsc::channel();
    let running = first(claim_instance(folder.path()).unwrap());
    running
        .on_show(folder.path(), move || asked.send(()).unwrap())
        .unwrap();

    for _ in 0..2 {
        let claim = claim_instance(folder.path()).unwrap();
        assert!(matches!(claim, Claim::Running { shown: true }));
        asks.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[test]
fn the_folder_is_free_again_once_the_first_is_gone() {
    let folder = tempfile::tempdir().unwrap();
    let running = first(claim_instance(folder.path()).unwrap());
    running.on_show(folder.path(), || {}).unwrap();
    drop(running);

    first(claim_instance(folder.path()).unwrap());
}

#[test]
fn each_folder_has_its_own_instance() {
    let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let _running = first(claim_instance(one.path()).unwrap());
    first(claim_instance(other.path()).unwrap());
}

#[test]
fn a_first_that_does_not_answer_still_counts_as_running() {
    let folder = tempfile::tempdir().unwrap();
    let _silent = first(claim_instance(folder.path()).unwrap());
    // A port left by an earlier run, now someone else's.
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = other.local_addr().unwrap().port();
    drop(other);
    std::fs::write(folder.path().join("instance.port"), port.to_string()).unwrap();

    let claim = claim_instance(folder.path()).unwrap();
    assert!(matches!(claim, Claim::Running { shown: false }));
}

#[test]
fn a_caller_saying_something_else_does_not_bring_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let (asked, asks) = mpsc::channel();
    let running = first(claim_instance(folder.path()).unwrap());
    running
        .on_show(folder.path(), move || asked.send(()).unwrap())
        .unwrap();
    let port: u16 = std::fs::read_to_string(folder.path().join("instance.port"))
        .unwrap()
        .parse()
        .unwrap();

    let mut stranger = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();

    assert!(asks.recv_timeout(Duration::from_millis(500)).is_err());
}
