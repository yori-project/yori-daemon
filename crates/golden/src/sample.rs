//! Samples of any type that serde can read, made from its shape alone:
//! every field filled, every `Option` given a value, every list two items
//! and every map two entries, and each number near its type's limit
//! (unsigned near its maximum, signed near its minimum, a `u8` or `i8` past
//! 0x7f), so a field whose type is widened encodes or reads otherwise. The
//! numbers come from a counter, so no two are alike. Each enum takes its
//! variants in turn, a place at a time (`turns`), and samples are made until
//! every place found has taken all of its variants.
//!
//! Two types of the same shape (a release's and a frozen copy of it) get
//! the same samples, so whatever differs between their encodings is the
//! types' own doing.
//!
//! Only for formats that aren't self-describing (postcard), and only for
//! types that read their own shape: a type that asks to be told what it
//! is given (`deserialize_any`, as an untagged enum or a flattened struct
//! does) can't be sampled.

mod access;
mod turns;

use access::{Items, Variant};
use serde::de::value::Error;
use serde::de::{self, DeserializeOwned, Error as _, Visitor};
use turns::{Position, Turns};

/// How many items a list holds, and entries a map: two, so a list's
/// count and each item's bounds are seen.
const LIST_ITEMS: usize = 2;

/// Samples of `T` that between them give every enum inside it each of its
/// variants.
pub fn samples<T: DeserializeOwned>() -> Vec<T> {
    made_in_turn(None)
}

/// Samples of the enum `T` as its variant `variant` (counted from 0, as
/// `variant_names` lists them), that between them give every enum inside
/// it each of its variants.
pub fn samples_of_variant<T: DeserializeOwned>(variant: usize) -> Vec<T> {
    made_in_turn(Some(variant))
}

/// The first of `T`'s samples, for a file that holds one value: its
/// enums take their first variants alone.
pub fn sample<T: DeserializeOwned>() -> T {
    made(&mut Sampler::new(None))
}

fn made_in_turn<T: DeserializeOwned>(outer_variant: Option<usize>) -> Vec<T> {
    let mut sampler = Sampler::new(outer_variant);
    let mut made_so_far = vec![made(&mut sampler)];
    while !sampler.turns.all_taken() {
        sampler.start_again(outer_variant);
        made_so_far.push(made(&mut sampler));
    }
    made_so_far
}

fn made<T: DeserializeOwned>(sampler: &mut Sampler) -> T {
    T::deserialize(sampler).unwrap_or_else(|e| panic!("sampling {}: {e}", std::any::type_name::<T>()))
}

/// Makes samples: the counter one sample's numbers come from, the place
/// in it being made, the types being made there (a type inside itself
/// gets no `Option`'s value and no list's items, so it ends), the variant
/// the outermost enum takes if one was asked for, and the turns every
/// place's enum has had over all the samples.
struct Sampler {
    counter: u64,
    position: Position,
    within: Vec<(&'static str, &'static [&'static str])>,
    inside_itself: usize,
    outer_variant: Option<usize>,
    turns: Turns,
}

impl Sampler {
    fn new(outer_variant: Option<usize>) -> Sampler {
        let (position, within) = (Vec::new(), Vec::new());
        Sampler { counter: 0, position, within, inside_itself: 0, outer_variant, turns: Turns::default() }
    }

    /// Ready to make the next sample, keeping the turns taken.
    fn start_again(&mut self, outer_variant: Option<usize>) {
        self.counter = 0;
        self.outer_variant = outer_variant;
    }

    fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    /// How many items a list or map holds here.
    fn items(&self) -> usize {
        if self.inside_itself > 0 { 0 } else { LIST_ITEMS }
    }

    /// Make a part at `at`, one level below the place being made.
    fn at<R>(&mut self, at: usize, make: impl FnOnce(&mut Sampler) -> R) -> R {
        self.position.push(at as u32);
        let made = make(self);
        self.position.pop();
        made
    }

    /// Make the type `name` (of `parts`, its fields' or variants' names),
    /// noting whether it is inside itself.
    fn within<R>(
        &mut self,
        name: &'static str,
        parts: &'static [&'static str],
        make: impl FnOnce(&mut Sampler) -> R,
    ) -> R {
        let again = self.within.contains(&(name, parts));
        self.within.push((name, parts));
        self.inside_itself += usize::from(again);
        let made = make(self);
        self.inside_itself -= usize::from(again);
        self.within.pop();
        made
    }

    /// The variant the enum `name` takes here.
    fn variant(&mut self, name: &'static str, variants: &'static [&'static str]) -> Result<usize, Error> {
        match self.outer_variant.take() {
            Some(asked) if asked >= variants.len() => {
                Err(Error::custom(format!("{name} has {} variants, not {}", variants.len(), asked + 1)))
            }
            Some(asked) => Ok(asked),
            None => Ok(self.turns.next(&self.position, variants.len())),
        }
    }
}

/// An unsigned number near its type's maximum; for `u8`, past 0x7f.
macro_rules! unsigned {
    ($($method:ident $visit:ident $t:ty;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            let below = self.next() % (<$t>::MAX / 2) as u64;
            visitor.$visit(<$t>::MAX - below as $t)
        }
    )*};
}

/// A signed number near its type's minimum; for `i8`, below -0x40.
macro_rules! signed {
    ($($method:ident $visit:ident $t:ty;)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            let above = self.next() % (<$t>::MAX / 2) as u64;
            visitor.$visit(<$t>::MIN + above as $t)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for &mut Sampler {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("a sample needs the type's shape, and this type asks for any"))
    }

    unsigned! {
        deserialize_u8 visit_u8 u8;
        deserialize_u16 visit_u16 u16;
        deserialize_u32 visit_u32 u32;
        deserialize_u64 visit_u64 u64;
        deserialize_u128 visit_u128 u128;
    }

    signed! {
        deserialize_i8 visit_i8 i8;
        deserialize_i16 visit_i16 i16;
        deserialize_i32 visit_i32 i32;
        deserialize_i64 visit_i64 i64;
        deserialize_i128 visit_i128 i128;
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next();
        visitor.visit_bool(n % 2 == 1)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next();
        visitor.visit_f32(n as f32 + 0.5)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next();
        visitor.visit_f64(n as f64 + 0.25)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next();
        visitor.visit_char(char::from(b'a' + (n % 26) as u8))
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next();
        visitor.visit_string(format!("s{n}"))
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_byte_buf(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let n = self.next() as u8;
        visitor.visit_byte_buf(vec![n, n.wrapping_add(1), n.wrapping_add(2)])
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        if self.inside_itself > 0 {
            return visitor.visit_none();
        }
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Error> {
        self.within(name, &[], |sampler| visitor.visit_newtype_struct(sampler))
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let count = self.items();
        visitor.visit_seq(Items::new(self, count))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_seq(Items::new(self, len))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.within(name, &[], |sampler| sampler.deserialize_tuple(len, visitor))
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let count = self.items();
        visitor.visit_map(Items::new(self, count))
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.within(name, fields, |sampler| sampler.deserialize_tuple(fields.len(), visitor))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let variant = self.variant(name, variants)?;
        self.within(name, variants, |sampler| visitor.visit_enum(Variant { sampler, variant }))
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("a sample is read by position, never by name"))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("a sample leaves nothing to skip"))
    }

    fn is_human_readable(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
