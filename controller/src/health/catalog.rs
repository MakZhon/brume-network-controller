use super::{ModelError, Series};
use serde::{Serialize, Serializer};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceId {
    Youtube,
    Discord,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    Network,
    WebTcp,
    WebQuic,
    ApiTcp,
    ApiQuic,
    VideoTcp,
    VideoQuic,
    GatewayWs,
    VoiceSignaling,
    VoiceMedia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Tcp,
    Http2,
    Http3,
    #[serde(rename = "websocket")]
    WebSocket,
}

impl Protocol {
    pub(super) fn satisfies(self, expected: Self) -> bool {
        self == expected || matches!((self, expected), (Self::Http2, Self::Tcp))
    }
}

/// One static definition per visible row. Only the small typed key travels with a sample.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Check {
    pub series: &'static str,
    pub service_id: Option<ServiceId>,
    pub check_id: CheckId,
    pub capability: &'static str,
    pub probe_kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_protocol: Option<Protocol>,
}

impl Check {
    pub fn key(&self) -> Series {
        match self.service_id {
            None => Series::Network,
            Some(service) => Series::Service(service, self.check_id),
        }
    }
}

const fn service(
    service_id: ServiceId,
    check_id: CheckId,
    series: &'static str,
    capability: &'static str,
    probe_kind: &'static str,
    expected_protocol: Option<Protocol>,
) -> Check {
    Check {
        series,
        service_id: Some(service_id),
        check_id,
        capability,
        probe_kind,
        expected_protocol,
    }
}

use CheckId::*;
use Protocol::{Http3, Tcp, WebSocket};
use ServiceId::{Discord, Youtube};

pub(super) static CHECKS: &[Check] = &[
    Check {
        series: "network",
        service_id: None,
        check_id: Network,
        capability: "network",
        probe_kind: "control_pair",
        expected_protocol: Some(Tcp),
    },
    service(Youtube, WebTcp, "web_tcp", "web", "http_request", Some(Tcp)),
    service(
        Youtube,
        WebQuic,
        "web_quic",
        "web",
        "http_request",
        Some(Http3),
    ),
    service(Youtube, ApiTcp, "api_tcp", "api", "http_request", Some(Tcp)),
    service(
        Youtube,
        ApiQuic,
        "api_quic",
        "api",
        "http_request",
        Some(Http3),
    ),
    service(
        Youtube,
        VideoTcp,
        "video_tcp",
        "video",
        "media_download",
        Some(Tcp),
    ),
    service(
        Youtube,
        VideoQuic,
        "video_quic",
        "video",
        "media_download",
        Some(Http3),
    ),
    service(
        Discord,
        WebTcp,
        "discord.web_tcp",
        "web",
        "http_request",
        Some(Tcp),
    ),
    service(
        Discord,
        ApiTcp,
        "discord.api_tcp",
        "api",
        "http_request",
        Some(Tcp),
    ),
    service(
        Discord,
        GatewayWs,
        "discord.gateway_ws",
        "gateway",
        "websocket_exchange",
        Some(WebSocket),
    ),
    service(
        Discord,
        VoiceSignaling,
        "discord.voice_signaling",
        "voice_signaling",
        "voice_session",
        None,
    ),
    service(
        Discord,
        VoiceMedia,
        "discord.voice_media",
        "voice_media",
        "bidirectional_audio",
        None,
    ),
    service(
        ServiceId::File,
        VideoTcp,
        "file_h2",
        "file",
        "media_download",
        Some(Protocol::Http2),
    ),
    service(
        ServiceId::File,
        VideoQuic,
        "file_h3",
        "file",
        "media_download",
        Some(Http3),
    ),
];

#[derive(Debug, Clone, Copy)]
pub enum Catalog {
    Youtube,
    MultiService,
    File,
}

impl Catalog {
    pub fn checks(self) -> impl Iterator<Item = &'static Check> {
        CHECKS.iter().filter(move |check| match self {
            Self::Youtube => matches!(check.service_id, None | Some(Youtube)),
            Self::MultiService => check.service_id != Some(ServiceId::File),
            Self::File => matches!(check.service_id, None | Some(ServiceId::File)),
        })
    }
}

pub(super) fn validate(checks: &[Check]) -> Result<(), ModelError> {
    let mut keys = BTreeSet::new();
    let mut names = BTreeSet::new();
    for check in checks {
        if check.service_id.is_none() != (check.check_id == Network) {
            return Err(ModelError::InvalidNetwork);
        }
        if !keys.insert(check.key()) {
            return Err(ModelError::DuplicateCheck(check.key()));
        }
        if !names.insert(check.series) {
            return Err(ModelError::DuplicateName(check.series));
        }
    }
    if !keys.contains(&Series::Network) {
        return Err(ModelError::InvalidNetwork);
    }
    Ok(())
}

impl Series {
    pub(super) fn definition(self) -> Option<&'static Check> {
        CHECKS.iter().find(|check| check.key() == self)
    }
}

impl Serialize for Series {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let check = self
            .definition()
            .ok_or_else(|| serde::ser::Error::custom("undeclared series"))?;
        serializer.serialize_str(check.series)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_rejects_duplicate_pairs_and_wire_names_including_network() {
        let network = CHECKS[0];
        let web = CHECKS[1];
        let alias = Check {
            series: "alias",
            ..web
        };
        assert_eq!(
            validate(&[network, web, alias]),
            Err(ModelError::DuplicateCheck(web.key()))
        );
        let other = Check {
            service_id: Some(Discord),
            ..web
        };
        assert_eq!(
            validate(&[network, web, other]),
            Err(ModelError::DuplicateName("web_tcp"))
        );
        assert_eq!(
            validate(&[
                network,
                Check {
                    series: "network",
                    ..web
                }
            ]),
            Err(ModelError::DuplicateName("network"))
        );
        assert_eq!(validate(&[web]), Err(ModelError::InvalidNetwork));
    }
}
