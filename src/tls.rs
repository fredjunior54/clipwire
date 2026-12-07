use crate::state::Identity;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::rustls::{
    self,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls13_signature, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, Error, ServerConfig, SignatureScheme,
};
use tokio_rustls::{client, TlsAcceptor, TlsConnector};

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
pub const PIN_MISMATCH: &str = "The server certificate differs from the saved pairing.";
const ALPN: &[u8] = b"clipwire/1";

pub fn acceptor(identity: Identity) -> Result<TlsAcceptor, String> {
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(
                vec![identity.certificate.into()],
                PrivatePkcs8KeyDer::from(identity.key).into(),
            )
            .map_err(|e| e.to_string())?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.send_tls13_tickets = 0;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub async fn dial(
    address: &str,
    pin: Option<&[u8]>,
) -> Result<client::TlsStream<TcpStream>, String> {
    let provider = rustls::crypto::ring::default_provider();
    let verifier = ServerVerifier {
        pin: pin.map(<[u8]>::to_vec),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    let name = ServerName::try_from("clipwire.invalid").map_err(|e| e.to_string())?;
    let stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let socket = TcpStream::connect(address)
            .await
            .map_err(|e| format!("Cannot connect to {address}: {e}"))?;
        TlsConnector::from(Arc::new(config))
            .connect(name, socket)
            .await
            .map_err(|e| {
                if matches!(e.get_ref().and_then(|source| source.downcast_ref::<Error>()), Some(Error::General(message)) if message == PIN_MISMATCH) {
                    PIN_MISMATCH.to_owned()
                } else {
                    format!("TLS handshake failed: {e}")
                }
            })
    })
    .await
    .map_err(|_| "Connection timed out.")??;
    check_alpn(stream.get_ref().1.alpn_protocol())?;
    Ok(stream)
}

pub fn check_alpn(protocol: Option<&[u8]>) -> Result<(), String> {
    if protocol == Some(ALPN) {
        Ok(())
    } else {
        Err("Incompatible Clipwire protocol.".into())
    }
}

#[derive(Debug)]
struct ServerVerifier {
    pin: Option<Vec<u8>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ServerVerifier {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        // Only `pair` can use an unpinned certificate. No clipboard or saved token is sent on it.
        if self.pin.as_deref().is_some_and(|pin| pin != cert.as_ref()) {
            return Err(Error::General(PIN_MISMATCH.into()));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("Clipwire requires TLS 1.3.".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
