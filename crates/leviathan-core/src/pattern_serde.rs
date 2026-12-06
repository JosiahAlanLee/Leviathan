use core::fmt;

use serde::de::{DeserializeSeed, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::control::{ControlLane, ControlProgram};
use crate::{
    straight_swing, AutomationRow, NoteCell, Pattern, LEGACY_NUM_LANES, NUM_LANES, ROWS_PER_PATTERN,
};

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

struct ReadPadded<'a, T, const N: usize>(&'a mut [T; N], &'static str);

impl<'de, T: Default + Deserialize<'de>, const N: usize> DeserializeSeed<'de>
    for ReadPadded<'_, T, N>
{
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_tuple(N, self)
    }
}

impl<'de, T: Default + Deserialize<'de>, const N: usize> Visitor<'de> for ReadPadded<'_, T, N> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} with at most {N} entries", self.1)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for index in 0..N {
            match seq.next_element()? {
                Some(value) => self.0[index] = value,
                None => {
                    for value in &mut self.0[index..] {
                        *value = T::default();
                    }
                    return Ok(());
                }
            }
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(N + 1, &self));
        }
        Ok(())
    }
}

struct ReadNoteLanes<'a>(&'a mut [[NoteCell; ROWS_PER_PATTERN]; NUM_LANES]);

impl<'de> DeserializeSeed<'de> for ReadNoteLanes<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_tuple(NUM_LANES, self)
    }
}

impl<'de> Visitor<'de> for ReadNoteLanes<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{LEGACY_NUM_LANES} or {NUM_LANES} note lanes")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for index in 0..NUM_LANES {
            match seq.next_element_seed(ReadRows(&mut self.0[index]))? {
                Some(()) => {}
                None if index == LEGACY_NUM_LANES => {
                    self.0[index..].fill([NoteCell::default(); ROWS_PER_PATTERN]);
                    return Ok(());
                }
                None => return Err(A::Error::invalid_length(index, &self)),
            }
        }
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(NUM_LANES + 1, &self));
        }
        Ok(())
    }
}

struct ReadControls<'a>(&'a mut ControlProgram);

impl<'de> DeserializeSeed<'de> for ReadControls<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_struct("ControlProgram", &["lanes"], self)
    }
}

impl<'de> Visitor<'de> for ReadControls<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a control program")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Field {
            Lanes,
        }

        if let Some(Field::Lanes) = map.next_key()? {
            map.next_value_seed(ReadPadded(&mut self.0.lanes, "controls.lanes"))?;
            if let Some(Field::Lanes) = map.next_key()? {
                return Err(A::Error::duplicate_field("lanes"));
            }
        } else {
            self.0.lanes.fill(ControlLane::default());
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        if seq
            .next_element_seed(ReadPadded(&mut self.0.lanes, "controls.lanes"))?
            .is_none()
        {
            self.0.lanes.fill(ControlLane::default());
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for ControlProgram {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut controls = Self::default();
        ReadControls(&mut controls).deserialize(deserializer)?;
        Ok(controls)
    }

    fn deserialize_in_place<D: Deserializer<'de>>(
        deserializer: D,
        controls: &mut Self,
    ) -> Result<(), D::Error> {
        ReadControls(controls).deserialize(deserializer)
    }
}

const PATTERN_FIELDS: &[&str] = &["length", "rate", "swing", "lanes", "automation", "controls"];

#[derive(Clone, Copy, Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum PatternField {
    Length,
    Rate,
    Swing,
    Lanes,
    Automation,
    Controls,
    #[serde(other)]
    Other,
}

struct ReadPattern<'a>(&'a mut Pattern);

impl<'de> Visitor<'de> for ReadPattern<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a pattern")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let pattern = self.0;
        let mut seen = [false; PATTERN_FIELDS.len()];
        while let Some(field) = map.next_key::<PatternField>()? {
            if matches!(field, PatternField::Other) {
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            let index = &mut seen[field as usize];
            if *index {
                return Err(A::Error::duplicate_field(PATTERN_FIELDS[field as usize]));
            }
            *index = true;
            match field {
                PatternField::Length => pattern.length = map.next_value()?,
                PatternField::Rate => pattern.rate = map.next_value()?,
                PatternField::Swing => pattern.swing = map.next_value()?,
                PatternField::Lanes => map.next_value_seed(ReadNoteLanes(&mut pattern.lanes))?,
                PatternField::Automation => {
                    map.next_value_seed(ReadPadded(&mut pattern.automation, "automation"))?
                }
                PatternField::Controls => {
                    map.next_value_seed(ReadControls(&mut pattern.controls))?
                }
                PatternField::Other => unreachable!(),
            }
        }
        for required in [
            PatternField::Length,
            PatternField::Rate,
            PatternField::Lanes,
            PatternField::Automation,
        ] {
            if !seen[required as usize] {
                return Err(A::Error::missing_field(PATTERN_FIELDS[required as usize]));
            }
        }
        if !seen[PatternField::Swing as usize] {
            pattern.swing = straight_swing();
        }
        if !seen[PatternField::Controls as usize] {
            pattern.controls.lanes.fill(ControlLane::default());
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let pattern = self.0;
        let missing = |index| A::Error::invalid_length(index, &"a pattern sequence");
        pattern.length = seq.next_element()?.ok_or_else(|| missing(0))?;
        pattern.rate = seq.next_element()?.ok_or_else(|| missing(1))?;
        pattern.swing = seq.next_element()?.unwrap_or_else(straight_swing);
        seq.next_element_seed(ReadNoteLanes(&mut pattern.lanes))?
            .ok_or_else(|| missing(3))?;
        seq.next_element_seed(ReadPadded(&mut pattern.automation, "automation"))?
            .ok_or_else(|| missing(4))?;
        if seq
            .next_element_seed(ReadControls(&mut pattern.controls))?
            .is_none()
        {
            pattern.controls.lanes.fill(ControlLane::default());
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for Pattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut pattern = Self::default();
        Self::deserialize_in_place(deserializer, &mut pattern)?;
        Ok(pattern)
    }

    fn deserialize_in_place<D: Deserializer<'de>>(
        deserializer: D,
        pattern: &mut Self,
    ) -> Result<(), D::Error> {
        deserializer.deserialize_struct("Pattern", PATTERN_FIELDS, ReadPattern(pattern))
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
}

pub(super) mod automation {
    use super::*;

    pub fn serialize<S: Serializer>(
        rows: &[AutomationRow; ROWS_PER_PATTERN],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.as_slice().serialize(serializer)
    }
}

pub(crate) mod controls {
    use super::*;
    use crate::control::ControlCell;

    pub fn serialize<S: Serializer>(
        rows: &[ControlCell; ROWS_PER_PATTERN],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        rows.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[ControlCell; ROWS_PER_PATTERN], D::Error> {
        let mut cells = [ControlCell::default(); ROWS_PER_PATTERN];
        ReadPadded(&mut cells, "controls.lanes[].cells").deserialize(deserializer)?;
        Ok(cells)
    }
}
