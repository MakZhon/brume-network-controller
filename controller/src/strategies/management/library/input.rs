use super::*;
use serde::de::{self, Visitor};
use std::collections::BTreeSet;

// Walk decoded keys before any Value conversion, including inside RawValue.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Unique)
    }
}
impl<'de> Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("unique JSON fields")
    }
    fn visit_map<M: de::MapAccess<'de>>(self, mut m: M) -> std::result::Result<Self, M::Error> {
        let mut keys = BTreeSet::new();
        while let Some(k) = m.next_key::<String>()? {
            if !keys.insert(k) {
                return Err(de::Error::custom("duplicate field"));
            }
            m.next_value::<Unique>()?;
        }
        Ok(self)
    }
    fn visit_seq<S: de::SeqAccess<'de>>(self, mut s: S) -> std::result::Result<Self, S::Error> {
        while s.next_element::<Unique>()?.is_some() {}
        Ok(self)
    }
    fn visit_unit<E>(self) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> std::result::Result<Self, E> {
        Ok(self)
    }
}

fn page() -> u32 {
    20
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Operation {
    Methods,
    State,
    List {
        #[serde(default)]
        offset: u32,
        #[serde(default = "page")]
        limit: u32,
    },
    History {
        strategy_id: String,
        #[serde(default)]
        offset: u32,
        #[serde(default = "page")]
        limit: u32,
    },
    Get {
        strategy_id: String,
        revision: u32,
    },
    Copy {
        strategy_id: String,
        revision: u32,
    },
    Create {
        strategy: Box<RawValue>,
    },
    Revise {
        strategy_id: String,
        expected_revision: u32,
        strategy: Box<RawValue>,
    },
    Delete {
        strategy_id: String,
        expected_revision: u32,
    },
    Validate {
        strategy: Box<RawValue>,
        #[serde(default, deserialize_with = "present")]
        binding_id: Option<String>,
        #[serde(default, deserialize_with = "present")]
        inventory: Option<Box<RawValue>>,
    },
    Catalog {
        expected_generation: i64,
        catalog: Box<RawValue>,
        #[serde(deserialize_with = "crate::strategies::wire::objects")]
        component_names: Vec<rules::Name>,
    },
    Assess {
        binding_id: String,
        strategy_id: String,
        revision: u32,
        expected_generation: i64,
    },
    Assign {
        binding_id: String,
        strategy_id: String,
        revision: u32,
        expected_generation: i64,
        #[serde(default)]
        accept_needs_review: bool,
    },
    Unassign {
        binding_id: String,
        expected_generation: i64,
    },
}
fn present<'de, D: de::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
pub(super) fn parse(op: &str, bytes: &[u8]) -> Result<Operation> {
    match op {
        "methods" => return Ok(Operation::Methods),
        "state" => return Ok(Operation::State),
        _ => (),
    }
    let raw = std::str::from_utf8(bytes).map_err(|_| bad())?;
    if !raw.trim_start().starts_with('{') {
        return Err(bad());
    }
    serde_json::from_str::<Unique>(raw).map_err(|_| bad())?;
    let request = serde_json::from_str(&format!("{{{}:{raw}}}", json!(op))).map_err(|_| bad())?;
    Ok(request)
}
