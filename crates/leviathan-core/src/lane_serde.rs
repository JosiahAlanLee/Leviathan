//! Read the original six-lane arrays and initialize the two added lanes.

use core::{fmt, marker::PhantomData};
use serde::de::{Error, IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::{LEGACY_NUM_LANES, NUM_LANES};

pub fn deserialize<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    deserializer: D,
) -> Result<[T; NUM_LANES], D::Error> {
    deserialize_with_defaults(deserializer, |_| T::default())
}

pub fn deserialize_with_defaults<'de, D, T, F>(
    deserializer: D,
    default: F,
) -> Result<[T; NUM_LANES], D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
    F: FnMut(usize) -> T,
{
    struct Lanes<T, F>(F, PhantomData<T>);

    impl<'de, T: Deserialize<'de>, F: FnMut(usize) -> T> Visitor<'de> for Lanes<T, F> {
        type Value = [T; NUM_LANES];

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "{LEGACY_NUM_LANES} or {NUM_LANES} lanes")
        }

        fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut lanes = core::array::from_fn(&mut self.0);
            for (index, lane) in lanes.iter_mut().enumerate() {
                match seq.next_element()? {
                    Some(value) => *lane = value,
                    None if index == LEGACY_NUM_LANES => return Ok(lanes),
                    None => return Err(A::Error::invalid_length(index, &self)),
                }
            }
            if seq.next_element::<IgnoredAny>()?.is_some() {
                return Err(A::Error::invalid_length(NUM_LANES + 1, &self));
            }
            Ok(lanes)
        }
    }

    deserializer.deserialize_tuple(NUM_LANES, Lanes(default, PhantomData))
}
