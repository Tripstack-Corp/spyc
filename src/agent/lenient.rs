//! Reading the few fields spyc uses of an agent's JSON record. Everything else
//! is skipped as it is parsed and never built, however much of the line it is.
//!
//! A record is another program's, so a field of a shape spyc doesn't expect is
//! absent and never fails the record: some tools' `toolUseResult` is a string.
//! That is why these aren't serde's derives, which refuse a record over one
//! such field, or over a key written twice; here the last one counts.

use std::borrow::Cow;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

/// What a field is read as: the default, unless the value has a shape it takes.
pub trait Field: Default {
    fn text(_: &str) -> Self {
        Self::default()
    }

    fn integer(_: i128) -> Self {
        Self::default()
    }

    fn flag(_: bool) -> Self {
        Self::default()
    }

    fn object<'de, A: MapAccess<'de>>(mut object: A) -> Result<Self, A::Error> {
        while object.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }

    fn array<'de, A: SeqAccess<'de>>(mut array: A) -> Result<Self, A::Error> {
        while array.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Self::default())
    }
}

/// The record on `line`, or `None` when it isn't JSON.
pub fn read<T: Field>(line: &[u8]) -> Option<T> {
    serde_json::from_slice::<Lenient<T>>(line).ok().map(|r| r.0)
}

impl Field for Option<String> {
    fn text(text: &str) -> Self {
        Some(text.to_owned())
    }
}

impl Field for Option<bool> {
    fn flag(flag: bool) -> Self {
        Some(flag)
    }
}

impl Field for Option<u64> {
    fn integer(n: i128) -> Self {
        n.try_into().ok()
    }
}

impl Field for Option<i64> {
    fn integer(n: i128) -> Self {
        n.try_into().ok()
    }
}

impl<T: Field> Field for Option<Vec<T>> {
    fn array<'de, A: SeqAccess<'de>>(mut array: A) -> Result<Self, A::Error> {
        let mut all = Vec::new();
        while let Some(Lenient(one)) = array.next_element()? {
            all.push(one);
        }
        Ok(Some(all))
    }
}

/// A `T` when the value is an object, for a reader that asks whether it is.
#[derive(Default)]
pub struct Object<T>(pub Option<T>);

impl<T: Field> Field for Object<T> {
    fn object<'de, A: MapAccess<'de>>(object: A) -> Result<Self, A::Error> {
        T::object(object).map(|read| Self(Some(read)))
    }
}

/// Nothing of the value, for [`Object`]'s question alone.
#[derive(Default)]
pub struct Skipped;

impl Field for Skipped {}

/// `T`, read by serde from a value of any shape.
pub struct Lenient<T>(pub T);

impl<'de, T: Field> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(value: D) -> Result<Self, D::Error> {
        struct AnyShape<T>(std::marker::PhantomData<T>);

        impl<'de, T: Field> Visitor<'de> for AnyShape<T> {
            type Value = T;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_str<E>(self, text: &str) -> Result<T, E> {
                Ok(T::text(text))
            }

            fn visit_u64<E>(self, n: u64) -> Result<T, E> {
                Ok(T::integer(n.into()))
            }

            fn visit_i64<E>(self, n: i64) -> Result<T, E> {
                Ok(T::integer(n.into()))
            }

            fn visit_f64<E>(self, _: f64) -> Result<T, E> {
                Ok(T::default())
            }

            fn visit_bool<E>(self, flag: bool) -> Result<T, E> {
                Ok(T::flag(flag))
            }

            fn visit_unit<E>(self) -> Result<T, E> {
                Ok(T::default())
            }

            fn visit_map<A: MapAccess<'de>>(self, object: A) -> Result<T, A::Error> {
                T::object(object)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, array: A) -> Result<T, A::Error> {
                T::array(array)
            }
        }

        value
            .deserialize_any(AnyShape(std::marker::PhantomData))
            .map(Lenient)
    }
}

/// An object's key, borrowed from the line unless it is written with escapes.
#[derive(Deserialize)]
pub struct Key<'a>(#[serde(borrow)] pub Cow<'a, str>);

/// Structs that are JSON objects, each field with the key it is read from.
macro_rules! records {
    ($($(#[$doc:meta])* struct $name:ident { $($key:literal => $field:ident: $ty:ty,)+ })+) => {$(
        $(#[$doc])*
        #[derive(Default)]
        struct $name {
            $($field: $ty,)+
        }

        impl $crate::agent::lenient::Field for $name {
            fn object<'de, A: serde::de::MapAccess<'de>>(mut object: A) -> Result<Self, A::Error> {
                use $crate::agent::lenient::{Key, Lenient};
                let mut read = Self::default();
                while let Some(Key(key)) = object.next_key()? {
                    match &*key {
                        $($key => read.$field = object.next_value::<Lenient<$ty>>()?.0,)+
                        _ => {
                            object.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(read)
            }
        }
    )+};
}
pub(crate) use records;

#[cfg(test)]
mod tests {
    use super::read;

    records! {
        #[derive(Debug, PartialEq)]
        struct Outer {
            "text" => text: Option<String>,
            "count" => count: Option<u64>,
            "signed" => signed: Option<i64>,
            "flag" => flag: Option<bool>,
            "inner" => inner: Inner,
            "list" => list: Option<Vec<Inner>>,
        }

        #[derive(Debug, PartialEq)]
        struct Inner {
            "text" => text: Option<String>,
        }
    }

    fn outer(line: &str) -> Outer {
        read(line.as_bytes()).unwrap_or_else(|| panic!("{line} is read"))
    }

    fn inner(text: &str) -> Inner {
        Inner {
            text: Some(text.to_owned()),
        }
    }

    #[test]
    fn each_field_is_read_from_the_shape_it_takes() {
        let line = r#"{"t\u0065xt":"a\nb","count":7,"signed":-7,"flag":false,
                       "inner":{"text":"in"},"list":[{"text":"one"},2]}"#;
        let expected = Outer {
            text: Some("a\nb".to_owned()),
            count: Some(7),
            signed: Some(-7),
            flag: Some(false),
            inner: inner("in"),
            list: Some(vec![inner("one"), Inner::default()]),
        };
        assert_eq!(outer(line), expected);
    }

    /// Every field of every other shape is absent, and the one after it read.
    #[test]
    fn an_unexpected_shape_is_an_absent_field_and_not_a_lost_record() {
        let shapes = [
            "null",
            "true",
            "7",
            "-7",
            "1.5",
            r#""s""#,
            "[]",
            "[[1],{}]",
            "{}",
            r#"{"a":[{}]}"#,
        ];
        let fields = [
            ("text", r#""s""#),
            ("count", "7"),
            ("signed", "7 -7"),
            ("flag", "true"),
            ("inner", "none"),
            ("list", "[] [[1],{}]"),
        ];
        for (field, takes) in fields {
            for shape in shapes {
                if takes.split(' ').any(|taken| taken == shape) {
                    continue;
                }
                let after = if field == "text" { "count" } else { "text" };
                let value = if field == "text" { "7" } else { r#""after""# };
                let line = format!(r#"{{"{field}":{shape},"{after}":{value}}}"#);
                let alone = format!(r#"{{"{after}":{value}}}"#);
                assert_eq!(outer(&line), outer(&alone), "{line}");
            }
        }
        for shape in shapes {
            assert_eq!(outer(shape), Outer::default(), "{shape}");
        }
    }

    #[test]
    fn a_key_written_twice_counts_as_its_last() {
        assert_eq!(
            outer(r#"{"text":"a","text":"b"}"#).text.as_deref(),
            Some("b")
        );
        assert_eq!(outer(r#"{"text":"a","text":1}"#).text, None);
    }

    /// What is skipped is only checked to be JSON: a record is read whatever
    /// a tool printed into it, half a surrogate pair and all.
    #[test]
    fn skipped_content_is_never_built() {
        let deep = format!("{}{}", "[".repeat(500), "]".repeat(500));
        let line = format!(r#"{{"output":{{"a":"\ud800","b":{deep}}},"text":"after"}}"#);
        assert_eq!(outer(&line).text.as_deref(), Some("after"));
        for torn in ["", "{", r#"{"text":"a""#, r#"{"text":"a"} x"#] {
            assert!(read::<Outer>(torn.as_bytes()).is_none(), "{torn}");
        }
    }
}
