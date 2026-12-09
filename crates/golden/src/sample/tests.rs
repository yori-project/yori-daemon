use super::{sample, samples, samples_of_variant};
use crate::variant_names;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Shape {
    Dot,
    Line(u32, String),
    Box { side: u16, label: Option<String>, tags: Vec<u8> },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Drawing {
    title: String,
    shape: Shape,
    counted: Option<u64>,
}

#[derive(Debug, PartialEq, Deserialize)]
enum Tree {
    Leaf(i8),
    Branch(Vec<Tree>),
}

#[derive(Debug, PartialEq, Deserialize)]
enum Colour {
    Red,
    Green,
}

#[derive(Debug, PartialEq, Deserialize)]
enum Mark {
    Plain,
    Coloured(Colour),
}

#[test]
fn every_field_is_filled_each_enum_in_turn() {
    let line = Shape::Line(u32::MAX - 2, "s3".into());
    let tags = vec![u8::MAX - 4, u8::MAX - 5];
    let boxed = Shape::Box { side: u16::MAX - 2, label: Some("s3".into()), tags };
    let drawing = |shape, counted| Drawing { title: "s1".into(), shape, counted: Some(counted) };
    let expected = [drawing(Shape::Dot, u64::MAX - 2), drawing(line, u64::MAX - 4), drawing(boxed, u64::MAX - 6)];
    assert_eq!(samples::<Drawing>(), expected);
}

#[test]
fn numbers_sit_near_their_types_limits() {
    assert_eq!(sample::<(u8, u16, u32, u64)>(), (u8::MAX - 1, u16::MAX - 2, u32::MAX - 3, u64::MAX - 4));
    assert_eq!(sample::<(i8, i16, i32, i64)>(), (i8::MIN + 1, i16::MIN + 2, i32::MIN + 3, i64::MIN + 4));
}

#[test]
fn every_place_takes_every_variant_of_every_enum_inside() {
    use Colour::*;
    use Mark::*;
    let expected = [[Plain, Plain], [Coloured(Red), Coloured(Red)], [Plain, Plain], [Coloured(Green), Coloured(Green)]];
    assert_eq!(samples::<[Mark; 2]>(), expected);
}

#[test]
fn an_asked_variant_is_the_one_made() {
    assert_eq!(samples_of_variant::<Shape>(0), [Shape::Dot]);
    assert_eq!(samples_of_variant::<Shape>(1), [Shape::Line(u32::MAX - 1, "s2".into())]);
    let tags = vec![u8::MAX - 3, u8::MAX - 4];
    assert_eq!(samples_of_variant::<Shape>(2), [Shape::Box { side: u16::MAX - 1, label: Some("s2".into()), tags }]);
}

#[test]
fn a_variant_past_the_last_is_refused() {
    let made = std::panic::catch_unwind(|| samples_of_variant::<Shape>(3));
    assert!(made.is_err());
}

#[test]
fn an_enums_variants_are_named_in_order() {
    assert_eq!(variant_names::<Shape>(), ["Dot", "Line", "Box"]);
}

#[test]
fn a_type_that_holds_itself_ends() {
    let leaves = Tree::Branch(vec![Tree::Leaf(i8::MIN + 1), Tree::Leaf(i8::MIN + 2)]);
    let branches = Tree::Branch(vec![Tree::Branch(Vec::new()), Tree::Branch(Vec::new())]);
    assert_eq!(samples_of_variant::<Tree>(1), [leaves, branches]);
}

#[test]
fn two_types_of_one_shape_encode_alike() {
    #[derive(Serialize, Deserialize)]
    struct Copy {
        title: String,
        shape: CopyShape,
        counted: Option<u64>,
    }
    #[derive(Serialize, Deserialize)]
    enum CopyShape {
        Dot,
        Line(u32, String),
        Box { side: u16, label: Option<String>, tags: Vec<u8> },
    }
    let encoded = |bytes: postcard::Result<Vec<u8>>| bytes.expect("encoding");
    let copies: Vec<Vec<u8>> = samples::<Copy>().iter().map(|c| encoded(postcard::to_stdvec(c))).collect();
    let drawings: Vec<Vec<u8>> = samples::<Drawing>().iter().map(|d| encoded(postcard::to_stdvec(d))).collect();
    assert_eq!(copies, drawings);
}
