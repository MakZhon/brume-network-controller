//! A projection of the argument file, never an argv or a configuration loader.
use crate::domain::{InspectError::*, Reading};
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Filter {
    pub protocol: &'static str,
    pub(crate) port: Option<u16>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Group {
    number: usize,
    pub filters: Vec<Filter>,
    pub(crate) hostlist: bool,
}

impl Group {
    fn new(number: usize) -> Self {
        Self {
            number,
            filters: Vec::new(),
            hostlist: false,
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Profiles {
    pub groups: Vec<Group>,
    pub partial: bool,
}

pub(crate) fn parse(text: &str) -> Reading<Profiles> {
    let mut groups = vec![Group::new(1)];
    let mut partial = false;
    for token in text.lines().flat_map(|line| {
        line.split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace()
    }) {
        if token == "--new" || token.starts_with("--new=") {
            if token == "--new=" {
                return Err(Malformed);
            }
            if groups.len() >= 32 {
                return Err(Limit);
            }
            groups.push(Group::new(groups.len() + 1));
            continue;
        }
        let Some((flag, value)) = token.split_once('=') else {
            partial = true;
            continue;
        };
        let group = groups.last_mut().unwrap();
        let protocol = match flag {
            "--filter-tcp" => "TCP",
            "--filter-udp" => "UDP",
            "--hostlist" if !value.is_empty() => {
                group.hostlist = true;
                continue;
            }
            _ => {
                partial = true;
                continue;
            }
        };
        if value.is_empty() {
            return Err(Malformed);
        }
        let port = value
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0 && value.bytes().all(|b| b.is_ascii_digit()));
        partial |= port.is_none();
        if let Some(previous) = group.filters.iter_mut().find(|f| f.protocol == protocol) {
            previous.port = None;
            partial = true;
        } else {
            group.filters.push(Filter { protocol, port });
        }
    }
    if groups.iter().all(|g| g.filters.is_empty() && !g.hostlist) {
        return Err(Unsupported);
    }
    partial |= groups.iter().any(|g| g.filters.is_empty());
    Ok(Profiles { groups, partial })
}
