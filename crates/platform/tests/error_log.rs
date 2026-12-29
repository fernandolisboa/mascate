use chrono::{DateTime, Local, TimeZone};
use mascate_platform::ErrorLog;

fn at(minute: u32) -> DateTime<Local> {
    Local.with_ymd_and_hms(2026, 12, 29, 10, minute, 0).unwrap()
}

#[test]
fn keeps_each_error_with_when_it_happened() {
    let folder = tempfile::tempdir().unwrap();
    let log = ErrorLog::new(folder.path());

    log.record(at(1), "could not sync the questions: timeout")
        .unwrap();
    log.record(at(2), "panicked at x.rs:1:\nboom").unwrap();

    assert_eq!(
        std::fs::read_to_string(log.file().unwrap()).unwrap(),
        "2026-12-29 10:01:00 could not sync the questions: timeout\n\
         2026-12-29 10:02:00 panicked at x.rs:1:\n    boom\n"
    );
}

#[test]
fn can_be_opened_before_anything_went_wrong() {
    let folder = tempfile::tempdir().unwrap();
    let log = ErrorLog::new(&folder.path().join("not-there-yet"));

    assert_eq!(std::fs::read_to_string(log.file().unwrap()).unwrap(), "");
}

#[test]
fn keeps_no_query_string_of_an_address() {
    let folder = tempfile::tempdir().unwrap();
    let log = ErrorLog::new(folder.path());

    log.record(
        at(0),
        "bad uri \"https://a.test/x?access_token=s3cret&b=1\" and http://b.test/y (why?)",
    )
    .unwrap();

    let written = std::fs::read_to_string(log.file().unwrap()).unwrap();
    assert!(!written.contains("s3cret"), "{written}");
    assert!(written.contains("\"https://a.test/x?…\" and http://b.test/y (why?)"));
}

#[test]
fn past_the_limit_keeps_only_the_log_before() {
    let folder = tempfile::tempdir().unwrap();
    let log = ErrorLog::new(folder.path()).with_limit(10);

    for (minute, message) in [(1, "first"), (2, "second"), (3, "third")] {
        log.record(at(minute), message).unwrap();
    }

    let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
    assert!(read("erros.log").ends_with("third\n"));
    assert!(read("erros.anterior.log").ends_with("second\n"));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}
