use super::*;

#[test]
fn a_fingerprint_shows_in_four_groups_or_its_ends() {
    assert_eq!(fp().to_string(), "4f2c 91d0 77ab a91e");
    assert_eq!(fp().short(), "4f2c…a91e");
    assert_eq!(fp().hex(), "4f2c91d077aba91e");
    assert_eq!(Fingerprint([0; 8]).to_string(), "0000 0000 0000 0000");
}
