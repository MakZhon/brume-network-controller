use axum::http::Version;
#[cfg(any(test, feature = "lab"))]
pub const NAME: &str = "lab.test";
pub const HTTP11: &[u8] = b"http/1.1";
pub const H2: &[u8] = b"h2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Http {
    H1,
    H2,
}

impl Http {
    pub fn alpn(self) -> &'static [u8] {
        match self {
            Self::H1 => HTTP11,
            Self::H2 => H2,
        }
    }

    pub fn version(self) -> Version {
        match self {
            Self::H1 => Version::HTTP_11,
            Self::H2 => Version::HTTP_2,
        }
    }
}

#[cfg(any(test, feature = "lab"))]
pub use fixture::*;
#[cfg(any(test, feature = "lab"))]
mod fixture {
    use super::*;
    use rcgen::{
        BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
        Issuer, KeyPair, KeyUsagePurpose, date_time_ymd,
    };
    use rustls::{ClientConfig, RootCertStore, ServerConfig, crypto::aws_lc_rs};
    use std::sync::Arc;
    use tokio_rustls::{LazyConfigAcceptor, TlsAcceptor, TlsConnector};

    #[derive(Clone, Copy, PartialEq, Eq)]
    #[allow(
        dead_code,
        reason = "Negative cases exercised in the integration target"
    )]
    pub enum Case {
        Trusted,
        OtherCa,
        WrongName,
        Expired,
        MissingAlpn,
        DisjointAlpn,
    }

    fn authority(name: &str) -> (Certificate, Issuer<'static, KeyPair>) {
        let mut ca = CertificateParams::default();
        ca.distinguished_name.push(DnType::CommonName, name);
        ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        ca.key_usages.push(KeyUsagePurpose::KeyCertSign);
        let key = KeyPair::generate().unwrap();
        (ca.self_signed(&key).unwrap(), Issuer::new(ca, key))
    }

    pub struct Lab {
        pub http: Http,
        pub client: TlsConnector,
        pub server: TlsAcceptor,
    }

    impl Lab {
        #[cfg(test)]
        pub fn new(case: Case) -> Self {
            Self::with_http(case, Http::H1)
        }

        pub fn with_http(case: Case, http: Http) -> Self {
            let (client, server) = configs(case, http.alpn(), rustls::DEFAULT_VERSIONS);
            Self {
                http,
                client: TlsConnector::from(Arc::new(client)),
                server: TlsAcceptor::from(Arc::new(server)),
            }
        }
    }

    pub fn configs(
        case: Case,
        alpn: &[u8],
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> (ClientConfig, ServerConfig) {
        let (client, server, _) = with_root(case, alpn, versions);
        (client, server)
    }

    pub fn with_root(
        case: Case,
        alpn: &[u8],
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> (ClientConfig, ServerConfig, Certificate) {
        let (root, issuer) = authority("Loopback CA");
        let mut roots = RootCertStore::empty();
        roots.add(root.der().clone()).unwrap();

        let issuer = if case == Case::OtherCa {
            authority("Untrusted CA").1
        } else {
            issuer
        };
        let name = if case == Case::WrongName {
            "other.test"
        } else {
            NAME
        };
        let mut params = CertificateParams::new(vec![name.into()]).unwrap();
        params
            .extended_key_usages
            .push(ExtendedKeyUsagePurpose::ServerAuth);
        if case == Case::Expired {
            params.not_after = date_time_ymd(2000, 1, 1);
        }
        let key = KeyPair::generate().unwrap();
        let leaf = params.signed_by(&key, &issuer).unwrap();
        let provider = Arc::new(aws_lc_rs::default_provider());
        let mut server = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions)
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf.der().clone()], key.into())
            .unwrap();
        server.alpn_protocols = match case {
            Case::MissingAlpn => vec![],
            Case::DisjointAlpn if alpn == H2 => vec![HTTP11.to_vec()],
            Case::DisjointAlpn => vec![H2.to_vec()],
            _ => vec![alpn.to_vec()],
        };
        let mut client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.alpn_protocols = vec![alpn.to_vec()];
        client.resumption = rustls::client::Resumption::disabled();
        (client, server, root)
    }

    // Stop before ServerHello for controlled disconnect, timeout and cancellation tests.
    pub async fn read_hello(socket: &mut tokio::net::TcpStream, http: Http) {
        let start = LazyConfigAcceptor::new(Default::default(), socket)
            .await
            .unwrap();
        let hello = start.client_hello();
        assert_eq!(hello.server_name(), Some(NAME));
        assert!(hello.alpn().unwrap().eq([http.alpn()]));
    }
}
