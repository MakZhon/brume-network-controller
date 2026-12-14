use crate::health::{
    Catalog, CheckId, Cycle, Event, Failure, Family, Measurement, Outcome, Path, Protocol,
    Revision, ServiceId, StreamKey, UnknownReason,
};
use serde::{Deserialize, Serialize};

pub const PERIOD_S: u64 = 30;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    #[default]
    Demo,
    QuicOnly,
    NetworkOnly,
    RevisionChange,
    Retention,
    MultiService,
}

impl TryFrom<&str> for Scenario {
    type Error = serde::de::value::Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::deserialize(serde::de::value::StrDeserializer::new(value))
    }
}

pub(super) fn catalog() -> [StreamKey; 4] {
    use Family::*;
    use Path::*;
    [
        ("client_a", Forward, V4),
        ("client_a", Forward, V6),
        ("client_b", Forward, V4),
        ("router_a", Output, V4),
    ]
    .map(|(id, path, family)| StreamKey {
        probe_id: id.into(),
        path,
        family,
    })
}

impl Scenario {
    pub fn check_catalog(self) -> Catalog {
        match self {
            Self::MultiService => Catalog::MultiService,
            _ => Catalog::Youtube,
        }
    }

    /// Generate at most one round ahead. Even the 48 h fixture is not a stored event list.
    pub(super) fn timeline(self) -> impl Iterator<Item = (u64, Event)> {
        use CheckId::*;
        use ServiceId::{Discord, Youtube};
        let rounds = match self {
            Self::MultiService => 9,
            Self::Demo => 8,
            Self::QuicOnly | Self::RevisionChange => 5,
            Self::NetworkOnly => 3,
            Self::Retention => 48 * 3600 / PERIOD_S,
        };
        (0..rounds).flat_map(move |i| {
            let at = i * PERIOD_S;
            let mut events = Vec::new();
            for (index, key) in catalog().into_iter().enumerate() {
                if index != 0 && self != Self::Retention && !(self == Self::Demo && index == 3) {
                    continue;
                }
                let changed = self == Self::RevisionChange && i >= 3;
                if changed && i == 3 {
                    events.push((
                        at,
                        Event::Revision {
                            stream: key.clone(),
                            revision: Revision(2),
                        },
                    ));
                }
                let mut cycle = Cycle {
                    stream: key,
                    revision: Revision(if changed { 2 } else { 1 }),
                    seq: if changed { i - 2 } else { i + 1 },
                    observed_at: at,
                    controls: [Measurement::new(Outcome::Pass); 2],
                    checks: Default::default(),
                };
                let fail = Outcome::Fail(Failure::Stall);
                let mut tcp = Outcome::Pass;
                let mut quic = Outcome::Pass;
                match self {
                    Self::MultiService => {
                        for check in [WebTcp, ApiTcp, GatewayWs, VoiceSignaling] {
                            cycle
                                .checks
                                .insert((Discord, check), Measurement::new(Outcome::Pass));
                        }
                        let voice = if i < 3 { fail } else { Outcome::Pass };
                        cycle
                            .checks
                            .insert((Discord, VoiceMedia), Measurement::new(voice));
                        if (3..6).contains(&i) {
                            quic = fail;
                        }
                    }
                    Self::NetworkOnly => {
                        cycle.controls = [Measurement::new(Outcome::Fail(Failure::Timeout)); 2];
                        tcp = fail;
                        quic = fail;
                    }
                    Self::RevisionChange if !changed => tcp = fail,
                    Self::Demo if index == 3 => quic = Outcome::UnsupportedTransport,
                    Self::Demo | Self::QuicOnly if matches!(i, 0 | 2 | 4) => quic = fail,
                    Self::Retention => {
                        if i % 6 < 3 {
                            tcp = fail;
                        }
                        quic = if index == 0 {
                            fail
                        } else {
                            Outcome::Unknown(UnknownReason::Missing)
                        };
                    }
                    _ => {}
                }
                if self != Self::NetworkOnly {
                    for check in [WebTcp, ApiTcp] {
                        cycle
                            .checks
                            .insert((Youtube, check), Measurement::new(Outcome::Pass));
                    }
                }
                cycle
                    .checks
                    .insert((Youtube, VideoTcp), Measurement::new(tcp));
                let mut video = Measurement::new(quic);
                if self == Self::MultiService {
                    video.observed_protocol = Some(Protocol::Http3);
                }
                cycle.checks.insert((Youtube, VideoQuic), video);
                events.push((at, Event::Cycle(cycle)));
            }
            events
        })
    }
}
