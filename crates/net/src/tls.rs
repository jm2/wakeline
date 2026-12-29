// SPDX-License-Identifier: GPL-3.0-or-later
//! TLS for QUIC without a certificate authority (ADR 0005).
//!
//! The host makes a self-signed certificate for each session. Joiners pin its
//! SHA-256 fingerprint, which they learn from discovery (or `--fp`). Manual
//! joins trust on first use and show the fingerprint.

use std::sync::{Arc, Mutex};

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use sha2::{Digest, Sha256};

/// SHA-256 of a certificate's DER bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    pub fn of(der: &[u8]) -> Fingerprint {
        Fingerprint(Sha256::digest(der).into())
    }
    pub fn to_hex(self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn from_hex(s: &str) -> Option<Fingerprint> {
        let s = s.trim();
        if s.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, o) in out.iter_mut().enumerate() {
            *o = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(Fingerprint(out))
    }
    /// A short form for people to compare by eye: the first 8 bytes in groups.
    pub fn short(self) -> String {
        let h = self.to_hex();
        format!("{}-{}-{}-{}", &h[0..4], &h[4..8], &h[8..12], &h[12..16])
    }
}

impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Fingerprint({})", self.short())
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// A fresh self-signed server config and its fingerprint.
pub fn server_config() -> Result<(quinn::ServerConfig, Fingerprint), String> {
    let ck = rcgen::generate_simple_self_signed(vec!["wakeline".to_string()])
        .map_err(|e| e.to_string())?;
    let cert = CertificateDer::from(ck.cert);
    let fp = Fingerprint::of(&cert);
    let key = PrivatePkcs8KeyDer::from(ck.signing_key.serialize_der());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .map_err(|e| e.to_string())?;
    tls.alpn_protocols = vec![proto::ALPN.to_vec()];
    let quic = QuicServerConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = quinn::ServerConfig::with_crypto(Arc::new(quic));
    cfg.transport_config(Arc::new(server_transport()));
    Ok((cfg, fp))
}

/// What a host lets each client send it. A client opens one stream and
/// sends small messages on it, and small datagrams; anything past that
/// would only be held in the host's memory, so it isn't allowed. The host
/// buffers a few megabytes at most for each client it sends to (keyframes
/// are the biggest).
fn server_transport() -> quinn::TransportConfig {
    let mut t = transport();
    t.max_concurrent_bidi_streams(1u32.into())
        .max_concurrent_uni_streams(0u32.into())
        .stream_receive_window((64u32 << 10).into())
        .receive_window((128u32 << 10).into())
        .datagram_receive_buffer_size(Some(64 << 10))
        .send_window(4 << 20);
    t
}

/// What a client lets a host send it: the one stream the match comes on,
/// and no others.
fn client_transport() -> quinn::TransportConfig {
    let mut t = transport();
    t.max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(1u32.into());
    t
}

/// Shared transport settings: keep-alives so idle LAN games don't time out,
/// and a short idle timeout so a vanished peer is noticed quickly.
fn transport() -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(std::time::Duration::from_secs(2)));
    t.max_idle_timeout(Some(
        std::time::Duration::from_secs(10)
            .try_into()
            .expect("10 s fits"),
    ));
    // Avoid kernel/driver UDP segmentation offload bugs (Windows USO has no
    // runtime fallback in quinn-udp, and Android kernels can fail GSO with
    // EIO); LAN game packets do not need GSO.
    t.enable_segmentation_offload(false);
    t
}

/// What the client learned about the server's certificate.
pub type Seen = Arc<Mutex<Option<Fingerprint>>>;

/// A client config that accepts exactly the `pinned` certificate, or (when
/// None) any certificate, recording its fingerprint in the returned [`Seen`].
pub fn client_config(pinned: Option<Fingerprint>) -> Result<(quinn::ClientConfig, Seen), String> {
    let seen: Seen = Arc::new(Mutex::new(None));
    let verifier = Arc::new(Pinned {
        pinned,
        seen: seen.clone(),
        provider: provider(),
    });
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![proto::ALPN.to_vec()];
    let quic = QuicClientConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut cfg = quinn::ClientConfig::new(Arc::new(quic));
    cfg.transport_config(Arc::new(client_transport()));
    Ok((cfg, seen))
}

#[derive(Debug)]
struct Pinned {
    pinned: Option<Fingerprint>,
    seen: Seen,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = Fingerprint::of(end_entity);
        *self.seen.lock().expect("fingerprint lock") = Some(fp);
        match self.pinned {
            Some(p) if p != fp => Err(rustls::Error::General(format!(
                "host certificate {} doesn't match the expected {}",
                fp.short(),
                p.short()
            ))),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
