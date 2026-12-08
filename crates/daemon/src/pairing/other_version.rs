//! A pairing or a join whose dialer speaks another version of the
//! pairing exchange than this machine ([`pair::VERSION`]): refused, saying
//! which side runs the older yori and so is to be updated. Read by the
//! dialer's person and this machine's alike, so each side is named, never
//! "you".

use yori_net::pair;

/// What a dialer that said hello in pairing version `theirs` is refused
/// with, and this machine says of it.
pub(crate) fn refused(theirs: u32) -> String {
    let older = match theirs < pair::VERSION {
        true => "the device that dialed",
        false => "this machine",
    };
    format!(
        "this machine speaks pairing version {}, the device that dialed it {theirs}: update yori on {older} \
         (`yori update`), then try again",
        pair::VERSION
    )
}

#[cfg(test)]
mod tests {
    use super::refused;
    use yori_net::pair;

    #[test]
    fn the_side_with_the_older_yori_is_told_to_update() {
        let older = refused(pair::VERSION - 1);
        assert!(older.contains("update yori on the device that dialed"), "{older}");
        let newer = refused(pair::VERSION + 1);
        assert!(newer.contains("update yori on this machine"), "{newer}");
    }
}
