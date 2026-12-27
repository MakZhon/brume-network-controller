//! Finite partitions for the two independent axes. A domain class enables
//! selectors; each selector owns a bitset of IP intervals, never a list of pairs.
use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

struct Budget(usize);
impl Budget {
    fn charge(&mut self, amount: usize) -> Result<(), Error> {
        self.0 = self.0.checked_sub(amount).ok_or(Error::Limit)?;
        Ok(())
    }
}

// One independent clause per selector. Walk shared binding exclusions once.
fn parts<'a>(rows: &'a [&ResolvedBinding]) -> impl Iterator<Item = &'a Selector> {
    rows.iter()
        .flat_map(|row| row.selectors.iter().chain(std::iter::once(&row.exclude)))
}

// One representative for each literal name, and one for the remainder
// below each suffix. Labels of length 1..3 suffice: 36^3 > 8192 terms.
fn child(parent: &str, names: &BTreeSet<&str>) -> Option<String> {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for len in 1..=3 {
        if parent.len() + 1 + len > 253 {
            break;
        }
        for i in 0..36usize.pow(len as u32) {
            let mut value = i;
            let mut label = String::new();
            for _ in 0..len {
                label.push(ALPHABET[value % 36] as char);
                value /= 36;
            }
            let candidate = format!("{label}.{parent}");
            if !names.contains(candidate.as_str()) {
                return Some(candidate);
            }
        }
    }
    None
}

fn domains(
    rows: &[&ResolvedBinding],
    budget: &mut Budget,
) -> Result<BTreeMap<Vec<bool>, Option<String>>, Error> {
    let mut names = BTreeSet::new();
    let mut suffixes = BTreeSet::new();
    for part in parts(rows) {
        budget.charge(part.exact.len() + part.suffix.len())?;
        names.extend(part.exact.keys().map(Arc::as_ref));
        suffixes.extend(part.suffix.keys().map(Arc::as_ref));
    }
    names.extend(&suffixes);
    let count: usize = rows.iter().map(|r| r.selectors.len()).sum();
    let mut classes = BTreeMap::new();
    let mut add = |name: Option<&str>| -> Result<(), Error> {
        budget.charge(count * (1 + name.map_or(0, |s| s.split('.').count())))?;
        let mut mask = Vec::with_capacity(count);
        for row in rows {
            let allowed = match name {
                None => !row.exclude.has_domains(),
                Some(n) => row.exclude.name_hit(n).is_none(),
            };
            mask.extend(row.selectors.iter().map(|s| {
                allowed && (!s.has_domains() || name.is_some_and(|n| s.name_hit(n).is_some()))
            }));
        }
        classes
            .entry(mask)
            .or_insert_with(|| name.map(str::to_owned));
        if classes.len() * (count + 256) > 1024 * 1024 {
            return Err(Error::Limit);
        }
        Ok(())
    };
    add(None)?;
    if !names.is_empty() {
        add(child("invalid", &names).as_deref())?;
        for name in &names {
            add(Some(name))?;
            if suffixes.contains(name)
                && let Some(other) = child(name, &names)
            {
                add(Some(&other))?;
            }
        }
    }
    Ok(classes)
}

fn next(ip: IpAddr) -> Option<IpAddr> {
    match ip {
        IpAddr::V4(a) => Some(IpAddr::V4(a.to_bits().checked_add(1)?.into())),
        IpAddr::V6(a) => Some(IpAddr::V6(a.to_bits().checked_add(1)?.into())),
    }
}

// IP membership changes only at a start or just past an inclusive end.
// The last bit denotes a finally unavailable IP, distinct from any known IP.
struct AddressClasses {
    points: Vec<IpAddr>,
    words: usize,
}

impl AddressClasses {
    fn new(rows: &[&ResolvedBinding], budget: &mut Budget) -> Result<Self, Error> {
        let mut points = BTreeSet::from([
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ]);
        for part in parts(rows) {
            budget.charge(part.networks.len())?;
            for n in part.networks.keys() {
                points.insert(n.start);
                points.extend(next(n.end));
            }
        }
        let words = (points.len() + 1).div_ceil(64);
        Ok(Self {
            points: points.into_iter().collect(),
            words,
        })
    }

    fn mark(&self, part: &Selector, bits: &mut [u64], budget: &mut Budget) -> Result<(), Error> {
        for net in part.networks.keys() {
            let start = self.points.partition_point(|p| *p < net.start);
            let end = self.points.partition_point(|p| *p <= net.end);
            budget.charge(end - start)?;
            for i in start..end {
                bits[i / 64] |= 1 << (i % 64);
            }
        }
        Ok(())
    }

    fn append_masks(
        &self,
        row: &ResolvedBinding,
        masks: &mut Vec<Vec<u64>>,
        budget: &mut Budget,
    ) -> Result<(), Error> {
        // Keep the unavailable-IP bit only for an unconstrained selector
        // without address exclusions. Never enable the padding bits.
        budget.charge(self.words)?;
        let mut allowed = vec![0u64; self.words];
        self.mark(&row.exclude, &mut allowed, budget)?;
        let end = self.points.len() + usize::from(row.exclude.networks.is_empty());
        for (i, word) in allowed.iter_mut().enumerate() {
            let width = (end - i * 64).min(64);
            let valid = if width == 64 {
                u64::MAX
            } else {
                (1u64 << width) - 1
            };
            *word = !*word & valid;
        }
        for selector in row.selectors.iter() {
            budget.charge(self.words)?;
            if selector.networks.is_empty() {
                masks.push(allowed.clone());
            } else {
                let mut bits = vec![0; self.words];
                self.mark(selector, &mut bits, budget)?;
                for (word, keep) in bits.iter_mut().zip(&allowed) {
                    *word &= *keep;
                }
                masks.push(bits);
            }
        }
        Ok(())
    }
}

struct Space {
    names: BTreeMap<Vec<bool>, Option<String>>,
    addresses: AddressClasses,
    masks: Vec<Vec<u64>>,
}

impl Space {
    fn build(rows: &[ResolvedBinding], ids: &[usize], budget: &mut Budget) -> Result<Self, Error> {
        let group: Vec<_> = ids.iter().map(|&i| &rows[i]).collect();
        let names = domains(&group, budget)?;
        let addresses = AddressClasses::new(&group, budget)?;
        let mut masks = Vec::new();
        for row in group {
            addresses.append_masks(row, &mut masks, budget)?;
        }
        Ok(Self {
            names,
            addresses,
            masks,
        })
    }

    fn analyze(
        &self,
        rows: &mut [ResolvedBinding],
        ids: &[usize],
        budget: &mut Budget,
        warnings: &mut Vec<String>,
    ) -> Result<(), Error> {
        let mut protocols = vec![None];
        for &i in ids {
            let protocol = rows[i].filter.protocol;
            if !protocols.contains(&protocol) {
                protocols.push(protocol);
            }
        }
        let words = self.addresses.words;
        let mut reachable = vec![false; ids.len()];
        let mut ties = vec![[0u64; TIE_WORDS]; ids.len()];
        let mut matches = vec![vec![0u64; words]; ids.len()];
        let mut covered = vec![0u64; words];
        for (enabled, name) in &self.names {
            budget.charge(words * self.masks.len())?;
            let mut k = 0;
            for (&id, union) in ids.iter().zip(&mut matches) {
                union.fill(0);
                for possible in &mut rows[id].possible {
                    if enabled[k] {
                        for (out, &mask) in union.iter_mut().zip(&self.masks[k]) {
                            *out |= mask;
                            *possible |= mask != 0;
                        }
                    }
                    k += 1;
                }
            }
            for &protocol in &protocols {
                budget.charge(words * ids.len())?;
                covered.fill(0);
                let mut same_priority = 0;
                for (i, &id) in ids.iter().enumerate() {
                    let row = &rows[id];
                    if row.priority != rows[ids[same_priority]].priority {
                        same_priority = i;
                    }
                    let eligible = |r: &ResolvedBinding| {
                        r.filter.protocol.is_none() || r.filter.protocol == protocol
                    };
                    if !eligible(row) || matches[i].iter().all(|&w| w == 0) {
                        continue;
                    }
                    for j in same_priority..i {
                        let earlier = &rows[ids[j]];
                        budget.charge(words)?;
                        if !eligible(earlier) {
                            continue;
                        }
                        for (word, (&a, &b)) in matches[i].iter().zip(&matches[j]).enumerate() {
                            if a & b == 0 {
                                continue;
                            }
                            if earlier.same_action(row) {
                                // Reuse the already budgeted intersection for plan diffs.
                                ties[i][ids[j] / 64] |= 1 << (ids[j] % 64);
                                break;
                            }
                            let bit = word * 64 + (a & b).trailing_zeros() as usize;
                            let mut sample = serde_json::json!({"transport": row.filter.transport, "port": row.filter.port});
                            if let Some(n) = name {
                                sample["domain"] = n.as_str().into();
                            }
                            if let Some(ip) = self.addresses.points.get(bit) {
                                sample["ip"] = ip.to_string().into();
                            }
                            if let Some(p) = protocol {
                                sample["protocol"] = serde_json::json!(p);
                            }
                            return Err(Error::Conflict(
                                earlier.id.0.clone(),
                                row.id.0.clone(),
                                sample.to_string(),
                            ));
                        }
                    }
                    for (seen, &mask) in covered.iter_mut().zip(&matches[i]) {
                        reachable[i] |= mask & !*seen != 0;
                        *seen |= mask;
                    }
                }
            }
        }
        for ((&id, visible), earlier) in ids.iter().zip(reachable).zip(ties) {
            rows[id].ties = earlier;
            if !visible {
                let row = &rows[id];
                let why = if row.possible.contains(&true) {
                    "fully shadowed by earlier bindings"
                } else {
                    "empty after exclusions"
                };
                warnings.push(format!("{}: {why}", row.id.0));
                rows[id].warning = Some(why);
            }
        }
        Ok(())
    }
}

pub(super) fn check(rows: &mut [ResolvedBinding]) -> Result<Vec<String>, Error> {
    // M3A compatibility guarantees a singleton port before we partition.
    let mut buckets = BTreeMap::<_, Vec<usize>>::new();
    for (id, row) in rows.iter().enumerate() {
        buckets
            .entry((row.filter.transport, row.filter.port))
            .or_default()
            .push(id);
    }
    let mut warnings = Vec::new();
    let mut budget = Budget(8_000_000);
    for ids in buckets.values() {
        if ids.len() == 1 && rows[ids[0]].exclude.empty() {
            rows[ids[0]].possible.fill(true);
            continue;
        }
        Space::build(rows, ids, &mut budget)?.analyze(rows, ids, &mut budget, &mut warnings)?;
    }
    Ok(warnings)
}
