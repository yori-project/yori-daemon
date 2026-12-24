use super::*;
use std::cell::{Cell, RefCell};

#[test]
fn cancellation_at_every_framing_byte_never_appends_cleanup_or_reports_complete() {
    let brief = "reviewed λ\nnext step".as_bytes();
    let expected = [OPEN, brief, CLOSE].concat();
    for stop in 0..expected.len() {
        let received = RefCell::new(Vec::new());
        let result = write_checked(
            brief,
            || received.borrow().len() < stop,
            |bytes| {
                received.borrow_mut().push(bytes[0]);
                Ok(1)
            },
        );
        assert_eq!(*received.borrow(), expected[..stop]);
        assert_eq!(result, incomplete(stop, brief.len()), "stop={stop}");
    }
}

#[test]
fn complete_requires_the_last_closing_byte_and_counts_only_utf8_brief() {
    let brief = "π\n\twork".as_bytes();
    let mut received = Vec::new();
    let result = write_checked(
        brief,
        || true,
        |bytes| {
            received.push(bytes[0]);
            Ok(1)
        },
    );
    assert_eq!(received, [OPEN, brief, CLOSE].concat());
    assert_eq!(result, PasteResult::Complete { bytes_written: brief.len() as u32 });
    assert!(!received.ends_with(b"\r"));
}

#[test]
fn write_errors_remain_incomplete_even_after_all_brief_bytes() {
    let brief = b"the brief";
    let written = Cell::new(0);
    let result = write_checked(
        brief,
        || true,
        |bytes| {
            if written.get() >= OPEN.len() + brief.len() {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            written.set(written.get() + bytes.len());
            Ok(bytes.len())
        },
    );
    assert_eq!(result, PasteResult::Incomplete { bytes_written: Some(brief.len() as u32) });
}

#[test]
fn blocked_write_checks_cancellation_before_each_continuation() {
    let attempts = Cell::new(0);
    let result = write_checked(
        b"brief",
        || attempts.get() < 3,
        |_| {
            attempts.set(attempts.get() + 1);
            Ok(0)
        },
    );
    assert_eq!(attempts.get(), 3);
    assert_eq!(result, PasteResult::Incomplete { bytes_written: Some(0) });
}
