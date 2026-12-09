//! The names of an enum's variants, from its shape.

use serde::de::value::Error;
use serde::de::{self, DeserializeOwned, Error as _, Visitor};

/// The names of the enum `T`'s variants, in their order.
pub fn variant_names<T: DeserializeOwned>() -> &'static [&'static str] {
    let mut probe = NameProbe(None);
    let _ = T::deserialize(&mut probe);
    probe.0.unwrap_or_else(|| panic!("{} isn't an enum", std::any::type_name::<T>()))
}

/// Finds an enum's variants' names: it answers nothing but the enum's
/// own call.
struct NameProbe(Option<&'static [&'static str]>);

impl<'de> de::Deserializer<'de> for &mut NameProbe {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("not an enum"))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Error> {
        self.0 = Some(variants);
        Err(Error::custom("only its variants' names were wanted"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}
