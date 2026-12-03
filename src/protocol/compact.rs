//! Compact tuples and selection bitmaps bound large-diff metadata without changing the in-memory model.

use super::{Change, ChangeKind, DiffRow};
use serde::{
    Deserializer, Serializer,
    de::{SeqAccess, Visitor},
    ser::SerializeSeq,
};
use std::fmt;

/// Large change-ID sets use hexadecimal bitmaps; small legacy arrays and whole-file null stay readable.
/// At most two 50k-line sides can contribute independently selectable changes.
pub(super) mod selection {
    use super::*;
    use serde::{de::Error as _, ser::Error as _};

    /// Maximum distinct change IDs from both admitted 50k-line document sides.
    const MAX_IDS: usize = 100_000;
    /// A nibble encodes four selection bits without an additional encoding dependency.
    const HEX: &[u8; 16] = b"0123456789abcdef";

    /// Encode whole-file null, small ID arrays or a bounded bitmap for large selections.
    pub fn serialize<S: Serializer>(
        ids: &Option<Vec<usize>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let Some(ids) = ids else {
            return serializer.serialize_none();
        };
        if ids.len() <= 128 {
            return serializer.serialize_some(ids);
        }
        let maximum = ids.iter().copied().max().unwrap_or(0);
        if maximum >= MAX_IDS {
            return Err(S::Error::custom("selection ID exceeds the diff limit"));
        }
        let mut nibbles = vec![0u8; maximum / 4 + 1];
        for &id in ids {
            nibbles[id / 4] |= 1 << (id % 4);
        }
        let mut encoded = String::with_capacity(nibbles.len() + 2);
        encoded.push_str("b:");
        for nibble in nibbles {
            encoded.push(HEX[nibble as usize] as char);
        }
        serializer.serialize_some(&encoded)
    }

    /// Decode selected IDs in canonical order; malformed input never becomes whole-file selection.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<usize>>, D::Error> {
        /// Preserve the semantic distinction between a whole file and an empty selected set.
        struct OptionalIds;
        impl<'de> Visitor<'de> for OptionalIds {
            type Value = Option<Vec<usize>>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("null, selected change IDs or a bounded bitmap")
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_any(Ids).map(Some)
            }
        }
        /// Decode either the compatible array form or the compact bitmap with a fixed upper bound.
        struct Ids;
        impl<'de> Visitor<'de> for Ids {
            type Value = Vec<usize>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("selected change IDs or a hexadecimal b: bitmap")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut ids = Vec::new();
                while let Some(id) = sequence.next_element::<usize>()? {
                    if ids.len() >= MAX_IDS || id >= MAX_IDS {
                        return Err(A::Error::custom("selection exceeds the diff limit"));
                    }
                    ids.push(id);
                }
                ids.sort_unstable();
                ids.dedup();
                Ok(ids)
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                let bitmap = value
                    .strip_prefix("b:")
                    .ok_or_else(|| E::custom("unknown selection encoding"))?;
                if bitmap.len() > MAX_IDS / 4 {
                    return Err(E::custom("selection bitmap exceeds the diff limit"));
                }
                let mut ids = Vec::new();
                for (index, byte) in bitmap.bytes().enumerate() {
                    let bits = match byte {
                        b'0'..=b'9' => byte - b'0',
                        b'a'..=b'f' => byte - b'a' + 10,
                        _ => return Err(E::custom("invalid hexadecimal selection bitmap")),
                    };
                    for bit in 0..4 {
                        if bits & (1 << bit) != 0 {
                            ids.push(index * 4 + bit);
                        }
                    }
                }
                Ok(ids)
            }
        }
        deserializer.deserialize_option(OptionalIds)
    }
}

/// The wire row is `(new, old, kind, change)`; the in-memory selection model stays unchanged.
pub(super) mod rows {
    use super::*;

    /// Write row tuples directly into the serializer without allocating a second row collection.
    pub fn serialize<S: Serializer>(rows: &[DiffRow], serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(rows.len()))?;
        for row in rows {
            sequence.serialize_element(&(row.new, row.old, row.kind, row.change))?;
        }
        sequence.end()
    }

    /// Allocate the final row model directly from the tuple stream.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<DiffRow>, D::Error> {
        /// Streaming visitor owns only the destination row vector.
        struct Rows;
        impl<'de> Visitor<'de> for Rows {
            type Value = Vec<DiffRow>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a sequence of diff row tuples")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::with_capacity(sequence.size_hint().unwrap_or(0).min(100_000));
                while let Some((new, old, kind, change)) =
                    sequence
                        .next_element::<(Option<usize>, Option<usize>, ChangeKind, Option<usize>)>(
                        )?
                {
                    rows.push(DiffRow {
                        new,
                        old,
                        kind,
                        change,
                    });
                }
                Ok(rows)
            }
        }
        deserializer.deserialize_seq(Rows)
    }
}

/// The wire change is `(id, old_start, old_end, new_start, new_end, kind)`.
pub(super) mod changes {
    use super::*;

    /// Write selectable-change tuples while preserving their stable IDs and exact source ranges.
    pub fn serialize<S: Serializer>(changes: &[Change], serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(changes.len()))?;
        for change in changes {
            sequence.serialize_element(&(
                change.id,
                change.old_start,
                change.old_end,
                change.new_start,
                change.new_end,
                change.kind,
            ))?;
        }
        sequence.end()
    }

    /// Read each change once into its final selection model.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<Change>, D::Error> {
        /// Streaming visitor avoids a parallel JSON value tree for large change lists.
        struct Changes;
        impl<'de> Visitor<'de> for Changes {
            type Value = Vec<Change>;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a sequence of selectable change tuples")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut changes =
                    Vec::with_capacity(sequence.size_hint().unwrap_or(0).min(100_000));
                while let Some((id, old_start, old_end, new_start, new_end, kind)) =
                    sequence.next_element::<(usize, usize, usize, usize, usize, ChangeKind)>()?
                {
                    changes.push(Change {
                        id,
                        old_start,
                        old_end,
                        new_start,
                        new_end,
                        kind,
                    });
                }
                Ok(changes)
            }
        }
        deserializer.deserialize_seq(Changes)
    }
}
