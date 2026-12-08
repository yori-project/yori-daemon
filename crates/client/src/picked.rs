//! One of several, picked by what a person typed: its name,
//! or at least 8 hex digits of its fingerprint, spaces allowed. Machines,
//! members and the devices of a chat are all picked so.

/// The fewest hex digits of a fingerprint a person types to name one.
pub const LEAST_DIGITS: usize = 8;

/// What `typed` picked among `all`.
#[derive(Debug, PartialEq, Eq)]
pub enum Picked<'a, T> {
    /// Exactly one.
    One(&'a T),
    /// None of them.
    Nothing,
    /// Several: one name, or a prefix, they share.
    Several(Vec<&'a T>),
}

/// The one of `all` whose name (`name_of`) is `typed`, else whose
/// fingerprint's 16 hex digits (`hex_of`) start with it, once it is at
/// least [`LEAST_DIGITS`] of them.
pub fn picked<'a, T>(
    all: &'a [T],
    typed: &str,
    name_of: impl Fn(&T) -> Option<&str>,
    hex_of: impl Fn(&T) -> String,
) -> Picked<'a, T> {
    let named: Vec<&T> = all.iter().filter(|one| name_of(one) == Some(typed)).collect();
    if !named.is_empty() {
        return one_or_several(named);
    }
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if !(LEAST_DIGITS..=16).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return Picked::Nothing;
    }
    one_or_several(all.iter().filter(|one| hex_of(one).starts_with(&digits)).collect())
}

fn one_or_several<T>(mut found: Vec<&T>) -> Picked<'_, T> {
    match found.len() {
        0 => Picked::Nothing,
        1 => Picked::One(found.remove(0)),
        _ => Picked::Several(found),
    }
}

/// The fewest digits of `hex` (at least [`LEAST_DIGITS`]) that name it
/// alone among `all` (it among them): what a person is shown to type.
pub fn shortest_prefix<'a>(hex: &'a str, all: &[String]) -> &'a str {
    let unique = |len: &usize| all.iter().filter(|other| other.starts_with(&hex[..*len])).count() <= 1;
    let len = (LEAST_DIGITS..hex.len()).find(unique).unwrap_or(hex.len());
    &hex[..len]
}

#[cfg(test)]
mod tests {
    use super::*;

    const KAI: (&str, &str) = ("kai", "4f2c91d077aba91e");
    const DESK: (&str, &str) = ("desk", "4f2c91d0ffff0000");
    const DESK_TOO: (&str, &str) = ("desk", "77aa00001234abcd");

    fn pick<'a>(all: &'a [(&str, &str)], typed: &str) -> Picked<'a, (&'a str, &'a str)> {
        picked(all, typed, |one| Some(one.0), |one| one.1.to_string())
    }

    #[test]
    fn by_name_or_a_prefix_of_eight_digits_or_more() {
        let all = [KAI, DESK];
        assert_eq!(pick(&all, "kai"), Picked::One(&KAI));
        assert_eq!(pick(&all, "4f2c 91d0 77ab"), Picked::One(&KAI));
        assert_eq!(pick(&all, "4F2C91D0FF"), Picked::One(&DESK));
        assert_eq!(pick(&all, "4f2c91d0"), Picked::Several(vec![&KAI, &DESK]), "a prefix they share");
        assert_eq!(pick(&all, "4f2c91d"), Picked::Nothing, "fewer than 8 digits");
        assert_eq!(pick(&all, "lin"), Picked::Nothing);
    }

    #[test]
    fn two_of_one_name_are_named_apart_by_their_fingerprints() {
        let all = [DESK, DESK_TOO];
        assert_eq!(pick(&all, "desk"), Picked::Several(vec![&DESK, &DESK_TOO]));
        assert_eq!(pick(&all, "77aa0000"), Picked::One(&DESK_TOO));
    }

    #[test]
    fn the_prefix_shown_is_the_shortest_that_names_one_alone() {
        let all = [KAI.1.to_string(), DESK.1.to_string(), DESK_TOO.1.to_string()];
        assert_eq!(shortest_prefix(DESK_TOO.1, &all), "77aa0000");
        assert_eq!(shortest_prefix(KAI.1, &all), "4f2c91d07");
        assert_eq!(shortest_prefix(DESK.1, &all), "4f2c91d0f");
    }
}
