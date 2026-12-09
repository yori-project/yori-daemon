//! How a sample hands its parts to the type being made: a list's items,
//! a tuple's or struct's fields, a map's entries, and an enum's variant.

use super::Sampler;
use serde::de::value::{Error, U32Deserializer};
use serde::de::{DeserializeSeed, EnumAccess, IntoDeserializer as _, MapAccess, SeqAccess, VariantAccess, Visitor};

/// A list's items, a tuple's or a struct's fields, or a map's entries,
/// each at its own position (a map's key and value apart).
pub(super) struct Items<'a> {
    pub(super) sampler: &'a mut Sampler,
    pub(super) count: usize,
    pub(super) made: usize,
}

impl<'a> Items<'a> {
    pub(super) fn new(sampler: &'a mut Sampler, count: usize) -> Items<'a> {
        Items { sampler, count, made: 0 }
    }

    /// Make the next part, at position `at` below this one.
    fn part<'de, T: DeserializeSeed<'de>>(&mut self, at: usize, seed: T) -> Result<T::Value, Error> {
        self.sampler.at(at, |sampler| seed.deserialize(sampler))
    }
}

impl<'de> SeqAccess<'de> for Items<'_> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        if self.made == self.count {
            return Ok(None);
        }
        self.made += 1;
        self.part(self.made, seed).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.count - self.made)
    }
}

impl<'de> MapAccess<'de> for Items<'_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        if self.made == self.count {
            return Ok(None);
        }
        self.made += 1;
        self.part(2 * self.made, seed).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        self.part(2 * self.made + 1, seed)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.count - self.made)
    }
}

/// The variant an enum takes, by its number; its fields sit below it.
pub(super) struct Variant<'a> {
    pub(super) sampler: &'a mut Sampler,
    pub(super) variant: usize,
}

impl<'de, 'a> EnumAccess<'de> for Variant<'a> {
    type Error = Error;
    type Variant = Variant<'a>;

    fn variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<(T::Value, Variant<'a>), Error> {
        let number: U32Deserializer<Error> = (self.variant as u32).into_deserializer();
        Ok((seed.deserialize(number)?, self))
    }
}

impl<'de> VariantAccess<'de> for Variant<'_> {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        let variant = self.variant;
        self.sampler.at(variant, |sampler| seed.deserialize(sampler))
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Error> {
        let variant = self.variant;
        self.sampler.at(variant, |sampler| visitor.visit_seq(Items::new(sampler, len)))
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value, Error> {
        self.tuple_variant(fields.len(), visitor)
    }
}
