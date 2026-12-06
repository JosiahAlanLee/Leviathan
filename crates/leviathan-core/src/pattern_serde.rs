use core::fmt;

use serde::de::{DeserializeSeed, Error, IgnoredAny, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{AutomationRow, NoteCell, LEGACY_NUM_LANES, NUM_LANES, ROWS_PER_PATTERN};

struct Rows<T>([T; ROWS_PER_PATTERN]);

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

impl<T: Serialize> Serialize for Rows<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de, T: Copy + Default + Deserialize<'de>> Deserialize<'de> for Rows<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut rows = [T::default(); ROWS_PER_PATTERN];
        ReadRows(&mut rows).deserialize(deserializer)?;
        Ok(Rows(rows))
    }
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
        Rows(*rows).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[AutomationRow; ROWS_PER_PATTERN], D::Error> {
        Rows::deserialize(deserializer).map(|rows| rows.0)
    }
}

pub(crate) mod controls {
    use super::*;
    use crate::control::ControlCell;
    pub fn serialize<S: Serializer>(rows: &[ControlCell; ROWS_PER_PATTERN], serializer: S) -> Result<S::Ok, S::Error> {
        Rows(*rows).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[ControlCell; ROWS_PER_PATTERN], D::Error> {
        Rows::deserialize(deserializer).map(|rows| rows.0)
    }
}
