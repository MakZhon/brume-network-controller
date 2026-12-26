use super::{
    Sample,
    attempt::{Attempt, Limits},
    driver,
    fallback::{self, Report},
    probe::{self, Target, Transport},
    quic,
    tls::Http,
};
use crate::health::StreamKey;
use axum::http::Version;
use quinn::{Endpoint, crypto::rustls::QuicClientConfig};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, DnsName, pem::PemObject},
};
use serde::Deserialize;
use std::{
    io::{self, Read},
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    sync::Arc,
};
use tokio::{
    sync::oneshot,
    time::{Duration, Instant, timeout},
};
use tokio_rustls::TlsConnector;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    address: SocketAddrV4,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    controls: [Destination; 2],
    file: Destination,
    ca_pem: String,
}

pub(crate) struct Profile {
    settings: Settings,
    h1: TlsConnector,
    h2: TlsConnector,
    h3: quinn::ClientConfig,
}

pub(super) fn client(
    roots: &RootCertStore,
    alpn: &[&[u8]],
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Result<ClientConfig, &'static str> {
    let mut cfg = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(versions)
    .map_err(|_| "unsupported_tls")?
    .with_root_certificates(roots.clone())
    .with_no_client_auth();
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    cfg.resumption = rustls::client::Resumption::disabled();
    Ok(cfg)
}

pub(super) fn h3_client(roots: &RootCertStore) -> Result<quinn::ClientConfig, &'static str> {
    let crypto = QuicClientConfig::try_from(client(roots, &[b"h3"], &[&rustls::version::TLS13])?)
        .map_err(|_| "unsupported_h3")?;
    Ok(quinn::ClientConfig::new(Arc::new(crypto)))
}

pub(super) fn endpoint(
    ip: Ipv4Addr,
    config: &quinn::ClientConfig,
    scope: driver::Scoped,
    path: super::paired::PathKind,
) -> std::io::Result<Endpoint> {
    let bind_ip = if ip.is_loopback() {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let socket = UdpSocket::bind((bind_ip, 0))?;
    path.prepare(&socket)
        .map_err(|_| io::Error::other(super::paired::MarkFailed))?;
    socket.set_nonblocking(true)?;
    let mut client = Endpoint::new(Default::default(), None, socket, Arc::new(scope))?;
    client.set_default_client_config(config.clone());
    Ok(client)
}

impl Profile {
    // Only the startup environment selects this file. No request can change it.
    pub fn load() -> Result<Self, &'static str> {
        let path = std::env::var_os("BNC_PROFILE").ok_or("not_configured")?;
        let mut data = Vec::new();
        if !std::fs::metadata(&path)
            .map_err(|_| "profile_unavailable")?
            .is_file()
        {
            return Err("invalid_profile");
        }
        let f = std::fs::File::open(path).map_err(|_| "profile_unavailable")?;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err("invalid_profile");
        }
        f.take(65537)
            .read_to_end(&mut data)
            .map_err(|_| "profile_unavailable")?;
        if data.len() > 65536 {
            return Err("invalid_profile");
        }
        Self::parse(&data)
    }
    fn parse(data: &[u8]) -> Result<Self, &'static str> {
        let settings: Settings = serde_json::from_slice(data).map_err(|_| "invalid_profile")?;
        for dest in settings.controls.iter().chain([&settings.file]) {
            let ip = dest.address.ip();
            if dest.address.port() == 0
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || DnsName::try_from(dest.name.as_str()).is_err()
            {
                return Err("invalid_target");
            }
        }
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(settings.ca_pem.as_bytes()) {
            roots
                .add(cert.map_err(|_| "invalid_ca")?)
                .map_err(|_| "invalid_ca")?;
        }
        if roots.is_empty() {
            return Err("invalid_ca");
        }
        let tcp = |http: Http| {
            client(&roots, &[http.alpn()], rustls::DEFAULT_VERSIONS)
                .map(|c| TlsConnector::from(Arc::new(c)))
        };
        Ok(Self {
            settings,
            h1: tcp(Http::H1)?,
            h2: tcp(Http::H2)?,
            h3: h3_client(&roots)?,
        })
    }

    async fn tcp(&self, target: Target, by: Option<Instant>) -> Attempt {
        let (dest, connector, http) = match target {
            Target::ControlA => (&self.settings.controls[0], &self.h1, Http::H1),
            Target::ControlB => (&self.settings.controls[1], &self.h1, Http::H1),
            _ => (&self.settings.file, &self.h2, Http::H2),
        };
        driver::run(async |scope| {
            probe::request(
                dest.address.into(),
                target,
                Transport::Https(&dest.name, connector, http),
                oneshot::channel().0,
                scope,
                Limits {
                    by,
                    ..Default::default()
                },
            )
            .await
        })
        .await
    }

    pub async fn sample(&self, stream: StreamKey, seq: u64) -> Result<Sample, &'static str> {
        let Attempt::Finished(a) = self.tcp(Target::ControlA, None).await else {
            return Err("interrupted");
        };
        let Attempt::Finished(b) = self.tcp(Target::ControlB, None).await else {
            return Err("interrupted");
        };
        let start = Instant::now();
        let by = Some(start + fallback::TOTAL);
        let dest = &self.settings.file;
        let h3 = driver::run(async |scope| {
            let client = endpoint(
                *dest.address.ip(),
                &self.h3,
                scope,
                super::paired::PathKind::Default,
            )?;
            let r = quic::request(
                &client,
                dest.address.into(),
                &dest.name,
                Target::Media,
                oneshot::channel().0,
                Limits {
                    by,
                    ..Default::default()
                },
            )
            .await;
            client.close(0u32.into(), b"");
            let _ = timeout(Duration::from_millis(500), client.wait_idle()).await;
            Ok::<_, std::io::Error>(r)
        })
        .await
        .map_err(|_| "udp_unavailable")?;
        let mut starts = vec![(Version::HTTP_3, Target::Media)];
        let (decision, h2) = fallback::second(&h3, by, async |by| {
            starts.push((Version::HTTP_2, Target::Media));
            self.tcp(Target::Media, by).await
        })
        .await;
        Sample::new(
            stream,
            seq,
            [a, b],
            Report {
                h3,
                h2,
                decision,
                starts,
                elapsed: start.elapsed(),
            },
        )
        .ok_or("interrupted")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        health::{Family, Outcome, Path, Protocol},
        measure::{server, tls},
    };
    use serde_json::json;

    #[tokio::test]
    async fn local_profile_requires_trust_and_checks_both_controls_and_fallback() {
        // Same address for the H2 server and a deliberately silent UDP socket.
        let control = server::bind().await;
        let file = server::bind().await;
        let udp = UdpSocket::bind(file.local_addr().unwrap()).unwrap();
        let lab = |http: Http| {
            let (client, server, root) =
                tls::with_root(tls::Case::Trusted, http.alpn(), rustls::DEFAULT_VERSIONS);
            let cert = data_encoding::BASE64.encode(root.der());
            (
                tls::Lab {
                    http,
                    client: TlsConnector::from(Arc::new(client)),
                    server: tokio_rustls::TlsAcceptor::from(Arc::new(server)),
                },
                format!("-----BEGIN CERTIFICATE-----\n{cert}\n-----END CERTIFICATE-----\n"),
            )
        };
        let (h1, ca1) = lab(Http::H1);
        let (h2, ca2) = lab(Http::H2);
        let dst = |addr| json!({"address":addr,"name":tls::NAME});
        let a = dst(control.local_addr().unwrap());
        let mut config =
            json!({"controls":[a,a],"file":dst(udp.local_addr().unwrap()),"ca_pem":""});
        assert!(matches!(
            Profile::parse(config.to_string().as_bytes()),
            Err("invalid_ca")
        ));
        config["ca_pem"] = json!(ca1 + &ca2);
        let profile = Profile::parse(config.to_string().as_bytes()).unwrap();
        let peer = async {
            for (listener, lab) in [(&control, &h1), (&control, &h1), (&file, &h2)] {
                let (_hold, stop) = oneshot::channel();
                assert_eq!(
                    server::serve(listener, server::Mode::Normal, Transport::TlsTcp(lab), stop)
                        .await,
                    1
                );
            }
        };
        let stream = StreamKey {
            probe_id: "profile_test".into(),
            path: Path::Loopback,
            family: Family::V4,
        };
        let (sample, ()) = timeout(
            Duration::from_secs(5),
            Box::pin(async { tokio::join!(Box::pin(profile.sample(stream, 1)), Box::pin(peer)) }),
        )
        .await
        .unwrap();
        let sample = sample.unwrap();
        assert!(
            sample
                .cycle
                .controls
                .iter()
                .all(|m| m.outcome == Outcome::Pass)
        );
        assert_eq!(sample.transfer.protocol, Some(Protocol::Http2));
        assert_eq!(sample.transfer.bytes, Some(probe::MEDIA_SIZE));
        assert_eq!(sample.transfer.h3, "ConnectTimeout");
    }
}
