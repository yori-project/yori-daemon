//! How a command's `--json` names the client crate's error: one rule for the
//! orchestration commands and `yori chat` alike.

use yori_client::Error;

/// `not_trusted` when the machine no longer trusts this home, `no_daemon`
/// when its daemon couldn't be reached, `refused` when it was and said no.
pub fn failed_why(e: &Error) -> &'static str {
    match e {
        Error::NotTrusted(_) => "not_trusted",
        Error::NotInstalled
        | Error::NoDaemon(_)
        | Error::NoAnswer(_)
        | Error::Disconnected
        | Error::Closed
        | Error::NoLocalDaemon => "no_daemon",
        Error::Refused(_)
        | Error::NotThere(_)
        | Error::AlreadyExists(_)
        | Error::NotEmpty(_)
        | Error::NotAnswered(_)
        | Error::Unsupported(_)
        | Error::SetupChanged
        | Error::Busy
        | Error::KeysNotSent => "refused",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_that_no_longer_trusts_this_home_is_told_apart_from_one_not_reached() {
        assert_eq!(failed_why(&Error::NotTrusted("your access to studio was removed".into())), "not_trusted");
        assert_eq!(failed_why(&Error::NoAnswer("no answer".into())), "no_daemon");
        assert_eq!(failed_why(&Error::Refused("no session called \"pair\"".into())), "refused");
        assert_eq!(failed_why(&Error::NotThere("/home/kai/gone".into())), "refused");
    }
}
