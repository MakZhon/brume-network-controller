//! Offline position syntax. The context intersection belongs to one call.
use super::*;
use serde_json::value::RawValue;

pub(super) const BUILTIN_POSITIONS: &str = include_str!("catalog/builtin/positions.json");

#[derive(Deserialize, Serialize, Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "lowercase")]
enum Marker {
    Host,
    Endhost,
    Sld,
    Midsld,
    Endsld,
    Method,
    Extlen,
    Sniext,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Description {
    id: Marker,
    name: String,
    description: String,
    contexts: Vec<Event>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Numeric {
    min: i32,
    max: i32,
    zero_allowed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Offset {
    min: i16,
    max: i16,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UrgentNumber {
    name: String,
    min: u16,
    max: u16,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BoundaryLabels {
    b: String,
    e: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MarkerReference {
    name: String,
    catalog: String,
    required: [String; 2],
    offset: Offset,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UrgentPointer {
    unit: String,
    numeric: UrgentNumber,
    boundaries: BoundaryLabels,
    position: MarkerReference,
}

impl UrgentPointer {
    pub(super) fn valid(&self) -> bool {
        self.unit == "bytes"
            && text(&self.numeric.name)
            && self.numeric.min == 0
            && self.numeric.max == u16::MAX
            && text(&self.boundaries.b)
            && text(&self.boundaries.e)
            && self.boundaries.b != self.boundaries.e
            && text(&self.position.name)
            && self.position.catalog == "position_catalog"
            && self.position.required == ["marker", "offset"]
            && self.position.offset.min == i16::MIN
            && self.position.offset.max == i16::MAX
    }
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum UrgentBoundary {
    #[serde(rename(deserialize = "b"))]
    Begin,
    #[serde(rename(deserialize = "e"))]
    End,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrappedPosition<'a> {
    #[serde(borrow)]
    position: &'a RawValue,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PositionCatalog {
    schema: u8,
    revision: String,
    unit: String,
    numeric: Numeric,
    offset: Offset,
    symbolic_transport: Transport,
    markers: Vec<Description>,
}

impl PositionCatalog {
    pub(super) fn load(input: &str) -> Result<Self> {
        if input.len() > 16 * 1024 {
            return Err("position catalog too large".into());
        }
        let catalog: Self = serde_json::from_str(input).map_err(|_| "invalid position catalog")?;
        // Typed deserialization above catches duplicates. A round trip also
        // rejects positional records and object-shaped enum tags.
        let shape: serde_json::Value = serde_json::from_str(input).map_err(|_| "invalid JSON")?;
        if serde_json::to_value(&catalog).map_err(|_| "invalid position metadata")? != shape
            || catalog.schema != 1
            || !id(&catalog.revision)
            || catalog.unit != "bytes"
            || catalog.symbolic_transport != Transport::Tcp
            || catalog.numeric.min != i32::MIN
            || catalog.numeric.max != i32::MAX
            || catalog.numeric.zero_allowed
            || catalog.offset.min != i16::MIN
            || catalog.offset.max != i16::MAX
            || catalog.markers.len() != 8
        {
            return Err("invalid position schema, shape or bounds".into());
        }
        let mut ids = BTreeSet::new();
        for m in &catalog.markers {
            let contexts: &[Event] = match m.id {
                Marker::Method => &[Event::HttpRequest],
                Marker::Extlen | Marker::Sniext => &[Event::ClientHello],
                _ => &[Event::HttpRequest, Event::ClientHello],
            };
            if !ids.insert(m.id)
                || !text(&m.name)
                || !text(&m.description)
                || m.contexts.len() != contexts.len()
                || !contexts.iter().all(|e| m.contexts.contains(e))
            {
                return Err("invalid marker description or context".into());
            }
        }
        Ok(catalog)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relative {
    #[serde(deserialize_with = "marker_string")]
    marker: Marker,
    offset: i16,
}

// A unit enum alone could accept {"host":null}. Require a JSON string first.
fn marker_string<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Marker, D::Error> {
    Marker::deserialize(serde::de::value::StringDeserializer::new(
        String::deserialize(d)?,
    ))
}

#[derive(Debug, Serialize)]
struct Item {
    field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<usize>,
    marker: Marker,
    offset: i16,
    resolution: &'static str,
}

#[derive(Debug, Serialize)]
pub struct SymbolicPositions {
    items: Vec<Item>,
    possible_contexts: Vec<Event>,
    context_check_required: bool,
}

impl SymbolicPositions {
    pub(super) fn new(event: Event, payload: Option<&[String]>) -> Self {
        let mut possible_contexts = Vec::new();
        for (context, kind) in [
            (Event::HttpRequest, "http_req"),
            (Event::ClientHello, "tls_client_hello"),
        ] {
            if (event == Event::Data || event == context)
                && payload.is_none_or(|types| types.iter().any(|s| s == kind))
            {
                possible_contexts.push(context);
            }
        }
        Self {
            items: Vec::new(),
            possible_contexts,
            context_check_required: event == Event::Data,
        }
    }

    pub(super) fn permits(&self, context: Event) -> bool {
        self.possible_contexts.contains(&context)
    }

    pub(super) fn finish(self) -> Option<Self> {
        (!self.items.is_empty()).then_some(self)
    }

    pub(super) fn check_urgent(
        &mut self,
        catalog: &PositionCatalog,
        transport: Transport,
        key: &str,
        spec: &UrgentPointer,
        raw: &RawValue,
    ) -> Result<Option<UrgentBoundary>> {
        // Dispatch by JSON shape: a unit enum can also deserialize from an
        // object, and ordinary positions would accept a nested integer.
        let value = raw.get();
        if value.starts_with('"') {
            return serde_json::from_str::<UrgentBoundary>(value)
                .map(Some)
                .map_err(|_| format!("{key}: expected boundary b or e"));
        }
        if value.starts_with('{') {
            let wrapper: WrappedPosition = serde_json::from_str(value)
                .map_err(|_| format!("{key}: expected only position"))?;
            if !wrapper.position.get().starts_with('{') {
                return Err(format!("{key}: position must be a marker object"));
            }
            self.check_one(catalog, transport, key, None, wrapper.position)?;
        } else {
            let n: u16 = serde_json::from_str(value).map_err(|_| {
                format!("{key}: expected integer 0..65535, b, e or wrapped position")
            })?;
            if !(spec.numeric.min..=spec.numeric.max).contains(&n) {
                return Err(format!("{key}: out of range"));
            }
        }
        Ok(None)
    }

    pub(super) fn check_field(
        &mut self,
        catalog: &PositionCatalog,
        transport: Transport,
        p: &Parameter,
        raw: &RawValue,
    ) -> Result<()> {
        match p.field {
            Field::Position => self.check_one(catalog, transport, &p.key, None, raw),
            Field::Positions { min, max } => {
                let elements: Vec<&RawValue> = serde_json::from_str(raw.get())
                    .map_err(|_| format!("{}: expected position array", p.key))?;
                if !(min..=max).contains(&elements.len()) {
                    return Err(format!("{}: expected {min}..={max} positions", p.key));
                }
                for (index, element) in elements.into_iter().enumerate() {
                    self.check_one(catalog, transport, &p.key, Some(index), element)?;
                }
                Ok(())
            }
            _ => Err("expected position field".into()),
        }
    }

    fn check_one(
        &mut self,
        catalog: &PositionCatalog,
        transport: Transport,
        field: &str,
        index: Option<usize>,
        raw: &RawValue,
    ) -> Result<()> {
        let label = index.map_or_else(|| field.to_owned(), |i| format!("{field}[{i}]"));
        // RawValue slices retain escaped duplicate keys and the exact JSON
        // shape. Never let Serde interpret a two-element tuple as a record.
        if !raw.get().starts_with('{') {
            let n: i32 = serde_json::from_str(raw.get())
                .map_err(|_| format!("{label}: expected nonzero i32 or marker object"))?;
            let bounds = &catalog.numeric;
            if !(bounds.min..=bounds.max).contains(&n) || (n == 0 && !bounds.zero_allowed) {
                return Err(format!("{label}: invalid numeric position"));
            }
            return Ok(());
        }
        let relative: Relative = serde_json::from_str(raw.get()).map_err(|_| {
            format!("{label}: expected known marker and i16 offset, each exactly once")
        })?;
        if transport != catalog.symbolic_transport {
            return Err(format!("{label}: symbolic positions require TCP"));
        }
        if !(catalog.offset.min..=catalog.offset.max).contains(&relative.offset) {
            return Err(format!("{label}: offset out of bounds"));
        }
        let marker = catalog
            .markers
            .iter()
            .find(|m| m.id == relative.marker)
            .ok_or_else(|| format!("{label}: unknown marker"))?;
        self.possible_contexts
            .retain(|e| marker.contexts.contains(e));
        if self.possible_contexts.is_empty() {
            return Err(format!(
                "{label}: no common context for event, payload and markers"
            ));
        }
        self.items.push(Item {
            field: field.to_owned(),
            index,
            marker: relative.marker,
            offset: relative.offset,
            resolution: "not_computed",
        });
        Ok(())
    }
}
