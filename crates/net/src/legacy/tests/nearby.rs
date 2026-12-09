//! What a daemon announces nearby: the service, and a record's TXT
//! properties with a key code's tag and without one.

use super::golden;
use crate::legacy::nearby::{FINGERPRINT_KEY, NAME_KEY, Record, SERVICE, TAG_KEY};
use yori_golden::listed;
use yori_proto::legacy::Fingerprint;

const RECORDS_FILE: &str = "nearby/records.txt";

#[test]
fn legacy_holds_what_a_daemon_announces() {
    assert_eq!(String::from_utf8(golden().read(RECORDS_FILE)).expect("text"), announced(), "legacy says otherwise");
    for record in records() {
        let properties = record.properties();
        let get = |key: &str| properties.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let name = get(NAME_KEY).expect("a name");
        let read = Record::read(name, get(FINGERPRINT_KEY).expect("a fingerprint"), record.port, get(TAG_KEY));
        assert_eq!(read, Some(record), "legacy reads otherwise");
    }
}

#[test]
fn release_agrees_on_what_a_daemon_announces() {
    assert_eq!(crate::nearby::SERVICE, SERVICE, "0.1.1 announces under another service");
    for record in records() {
        let release = crate::nearby::Record {
            name: record.name.clone(),
            fingerprint: crate::Fingerprint(record.fingerprint.0),
            port: record.port,
            tag: record.tag,
        };
        let properties = release.properties();
        assert_eq!(properties, record.properties(), "0.1.1 announces otherwise");
        let get = |key: &str| properties.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let read = crate::nearby::Record::read(
            get(NAME_KEY).expect("a name"),
            get(FINGERPRINT_KEY).expect("a fingerprint"),
            record.port,
            get(TAG_KEY),
        );
        assert_eq!(format!("{read:?}"), format!("{:?}", Some(&record)), "0.1.1 reads otherwise");
    }
    golden().check(RECORDS_FILE, announced().as_bytes());
}

/// A record with a live key code's tag, and one without.
fn records() -> [Record; 2] {
    [
        Record {
            name: "studio".into(),
            fingerprint: Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]),
            port: 4710,
            tag: Some(0x0bef),
        },
        Record { name: "lab".into(), fingerprint: Fingerprint([0xa0; 8]), port: 40_123, tag: None },
    ]
}

/// The service, then each record's TXT properties after its port.
fn announced() -> String {
    let mut lines = vec![("SERVICE", SERVICE.to_string())];
    for record in records() {
        lines.push(("port", record.port.to_string()));
        for (key, value) in record.properties() {
            lines.push(("txt", format!("{key}={value}")));
        }
    }
    listed(&lines)
}
