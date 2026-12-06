use core::{fmt, marker::PhantomData};

use serde::de::{DeserializeSeed, Error, IgnoredAny, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{AutomationRow, NoteCell, LEGACY_NUM_LANES, NUM_LANES, ROWS_PER_PATTERN};

struct ReadRows<'a, T>(&'a mut [T; ROWS_PER_PATTERN]);

impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for ReadRows<'_, T> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_tuple(ROWS_PER_PATTERN, self)
    }
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for ReadRows<'_, T> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "exactly {ROWS_PER_PATTERN} rows")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for index in 0..ROWS_PER_PATTERN {
            self.0[index] = seq
                .next_element()?
                .ok_or_else(|| A::Error::invalid_length(index, &self))?;
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(ROWS_PER_PATTERN + 1, &self));
        }
        Ok(())
    }
}

fn read_padded<'de, D, T, const N: usize>(
    deserializer: D, field: &'static str,
) -> Result<[T; N], D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    struct Padded<T, const N: usize>(&'static str, PhantomData<T>);

    impl<'de, T: Default + Deserialize<'de>, const N: usize> Visitor<'de> for Padded<T, N> {
        type Value = [T; N];

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "{} with at most {N} entries", self.0)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut values = core::array::from_fn(|_| T::default());
            for value in &mut values {
                let Some(next) = seq.next_element()? else { return Ok(values); };
                *value = next;
            }
            if seq.next_element::<IgnoredAny>()?.is_some() {
                return Err(A::Error::invalid_length(N + 1, &self));
            }
            Ok(values)
        }
    }

    deserializer.deserialize_tuple(N, Padded(field, PhantomData))
}

pub(super) mod lanes {
    use super::*;

    pub fn serialize<S: Serializer>(
        lanes: &[[NoteCell; ROWS_PER_PATTERN]; NUM_LANES],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(NUM_LANES)?;
        for lane in lanes {
            tuple.serialize_element(lane.as_slice())?;
        }
        tuple.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[[NoteCell; ROWS_PER_PATTERN]; NUM_LANES], D::Error> {
        struct NoteLanes;

        impl<'de> Visitor<'de> for NoteLanes {
            type Value = [[NoteCell; ROWS_PER_PATTERN]; NUM_LANES];

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{LEGACY_NUM_LANES} or {NUM_LANES} note lanes")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                // Write each lane into its final row storage. Mapping arrays of
                // Rows here creates extra whole-pattern stack temporaries.
                let mut lanes = [[NoteCell::default(); ROWS_PER_PATTERN]; NUM_LANES];
                for (index, lane) in lanes.iter_mut().enumerate() {
                    match seq.next_element_seed(ReadRows(lane))? {
                        Some(()) => {}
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

        deserializer.deserialize_tuple(NUM_LANES, NoteLanes)
    }
}

pub(super) mod automation {
    use super::*;

    pub fn serialize<S: Serializer>(
        rows: &[AutomationRow; ROWS_PER_PATTERN],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[AutomationRow; ROWS_PER_PATTERN], D::Error> {
        read_padded(deserializer, "automation")
    }
}

pub(crate) mod controls {
    use super::*;
    use crate::control::{ControlCell, ControlLane, MAX_CONTROL_LANES};
    pub fn serialize<S: Serializer>(rows: &[ControlCell; ROWS_PER_PATTERN], serializer: S) -> Result<S::Ok, S::Error> {
        rows.as_slice().serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[ControlCell; ROWS_PER_PATTERN], D::Error> {
        read_padded(deserializer, "controls.lanes[].cells")
    }

    pub fn deserialize_lanes<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[ControlLane; MAX_CONTROL_LANES], D::Error> {
        read_padded(deserializer, "controls.lanes")
    }

}
