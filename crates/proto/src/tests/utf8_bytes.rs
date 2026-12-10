//! Text that is `bytes` on the wire: bytes that aren't UTF-8 refused,
//! naming their field.

use crate::utf8_bytes::{maybe_text_of_bytes, text_of_bytes, texts_of_bytes, variable_of};

/// A path in Latin-1, as a machine whose file names aren't UTF-8 has it.
const NOT_UTF8: &[u8] = b"/home/kai/caf\xe9";

fn not_utf8() -> Vec<u8> {
    NOT_UTF8.to_vec()
}

#[test]
fn bytes_that_arent_utf8_are_refused_naming_their_field() {
    let why = text_of_bytes("the path", not_utf8()).unwrap_err();
    assert_eq!(format!("{why:#}"), "the path isn't UTF-8");
    assert_eq!(text_of_bytes("the path", "/home/kai/café".into()).unwrap(), "/home/kai/café");

    let why = maybe_text_of_bytes("the working folder", Some(not_utf8())).unwrap_err();
    assert_eq!(format!("{why:#}"), "the working folder isn't UTF-8");
    assert_eq!(maybe_text_of_bytes("the working folder", None).unwrap(), None);

    let why = texts_of_bytes("an argument", vec!["ls".into(), not_utf8()]).unwrap_err();
    assert_eq!(format!("{why:#}"), "an argument isn't UTF-8");
    assert_eq!(texts_of_bytes("an argument", vec!["ls".into(), "-l".into()]).unwrap(), ["ls", "-l"]);
}

#[test]
fn an_environment_variable_whose_name_or_value_isnt_utf8_is_refused_naming_which() {
    let why = variable_of(not_utf8(), "1".into()).unwrap_err();
    assert_eq!(format!("{why:#}"), "an environment variable's name isn't UTF-8");
    let why = variable_of("LANG".into(), not_utf8()).unwrap_err();
    assert_eq!(format!("{why:#}"), "an environment variable's value isn't UTF-8");
    assert_eq!(variable_of("LANG".into(), "C".into()).unwrap(), ("LANG".to_string(), "C".to_string()));
}
