//! TLS 1.3 with raw public keys (RFC 7250) on both sides:
//! the device key is the TLS key, each side proves it holds its own, and
//! each side's verifier accepts only an Ed25519 key, which it hands to
//! [`crate::quic`] to decide by. No certificates, no dates, no names: a
//! placeholder server name is sent ([`SERVER_NAME`]) and means nothing.
//!
//! No session tickets, no resumption and no early data:
//! every connection is a full handshake, so nothing a recorded handshake
//! carried can be replayed. Only rustls and *ring* do the cryptography
//! (sharing-and-security.md: no primitives of our own); this module only
//! says which key is acceptable.

use crate::key::{DeviceKey, PublicKey};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls13_signature_with_raw_key};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use std::sync::{Arc, Mutex};

/// The server name every dialer sends: a placeholder, since the key is
/// the identity (D6).
pub const SERVER_NAME: &str = "yori";

/// The DER of an Ed25519 SubjectPublicKeyInfo, before its 32 key bytes
/// (RFC 8410): SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING }.
const ED25519_SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// `key` as a SubjectPublicKeyInfo: what TLS carries in place of a
/// certificate.
pub fn spki(key: &PublicKey) -> Vec<u8> {
    let mut der = Vec::with_capacity(44);
    der.extend_from_slice(&ED25519_SPKI);
    der.extend_from_slice(key.as_bytes());
    der
}

/// The Ed25519 key a SubjectPublicKeyInfo holds, if that is exactly what
/// it is: anything else (RSA, P-256, an X.509 certificate, a weak key) is
/// refused.
pub fn key_of(spki: &[u8]) -> Option<PublicKey> {
    let rest = spki.strip_prefix(&ED25519_SPKI)?;
    let bytes: [u8; 32] = rest.try_into().ok()?;
    PublicKey::from_bytes(bytes).ok()
}

/// *ring*'s provider, as every connection uses it.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The algorithms a peer's signature is checked with: Ed25519 only.
fn algorithms() -> WebPkiSupportedAlgorithms {
    rustls::crypto::ring::default_provider().signature_verification_algorithms
}

/// `key` as rustls signs with it, and the raw public key it shows.
fn certified(key: &DeviceKey) -> Result<Arc<CertifiedKey>, rustls::Error> {
    let der = key.pkcs8_der()?;
    let signing = rustls::crypto::ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(der.as_slice()))?;
    Ok(Arc::new(CertifiedKey::new(vec![CertificateDer::from(spki(&key.public()))], signing)))
}

/// Check a peer's TLS 1.3 signature over `message` by the raw key in
/// `spki`, Ed25519 only.
fn check_signature(
    message: &[u8],
    spki: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    if dss.scheme != SignatureScheme::ED25519 {
        return Err(rustls::Error::PeerMisbehaved(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme));
    }
    verify_tls13_signature_with_raw_key(message, &SubjectPublicKeyInfoDer::from(spki.as_ref()), dss, &algorithms())
}

/// The key a peer showed, as TLS proved it: set by a verifier once the
/// peer's raw key is read, so a refusal can say which key answered.
#[derive(Clone, Debug, Default)]
pub struct Seen(Arc<Mutex<Option<PublicKey>>>);

impl Seen {
    pub fn get(&self) -> Option<PublicKey> {
        *self.0.lock().unwrap()
    }

    fn set(&self, key: PublicKey) {
        *self.0.lock().unwrap() = Some(key);
    }
}

/// Who a dialer accepts at the other end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Exactly this key: any other is refused in the handshake, before
    /// this side shows its own key.
    Key(PublicKey),
    /// A key with this fingerprint (as a machine announced itself on the
    /// LAN): any other is refused in the handshake, as for
    /// `Key`. The fingerprint is a label: what pairs is still decided by
    /// the code.
    Fingerprint(yori_proto::Fingerprint),
    /// Any Ed25519 key, which the caller then decides by (pairing).
    Any,
}

/// The dialing side's check of the machine it reached.
#[derive(Debug)]
struct ServerKey {
    expect: Expect,
    seen: Seen,
}

impl ServerCertVerifier for ServerKey {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = match (intermediates, key_of(end_entity)) {
            ([], Some(key)) => key,
            _ => return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)),
        };
        self.seen.set(key);
        match self.expect {
            Expect::Key(wanted) if wanted != key => {
                Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
            }
            Expect::Fingerprint(wanted) if wanted != key.fingerprint() => {
                Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // TLS 1.3 only: never reached.
        Err(rustls::Error::PeerIncompatible(rustls::PeerIncompatible::Tls12NotOffered))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        check_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// The accepting side's check of whoever dialed: any Ed25519 key, which
/// the daemon then decides by its trust store. A dialer
/// that shows none, or another kind of key, fails the handshake.
#[derive(Debug)]
struct ClientKey;

impl ClientCertVerifier for ClientKey {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        match (intermediates, key_of(end_entity)) {
            ([], Some(_)) => Ok(ClientCertVerified::assertion()),
            _ => Err(rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding)),
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(rustls::PeerIncompatible::Tls12NotOffered))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        check_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// The accepting side's TLS: this machine's key, a dialer's key required,
/// `alpns` offered, the first of them a dialer offers chosen, and no tickets or
/// early data.
pub fn server(key: &DeviceKey, alpns: &[&[u8]]) -> Result<rustls::ServerConfig, rustls::Error> {
    let resolver = rustls::server::AlwaysResolvesServerRawPublicKeys::new(certified(key)?);
    let mut config = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(ClientKey))
        .with_cert_resolver(Arc::new(resolver));
    config.alpn_protocols = alpns.iter().map(|a| a.to_vec()).collect();
    config.max_early_data_size = 0;
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    config.ticketer = Arc::new(NoTickets);
    Ok(config)
}

/// The dialing side's TLS: this home's key, `expect` at the other end,
/// the ALPNs `alpns` (the other end chooses among them), no resumption and no
/// early data. `Seen` gets the key that answered.
pub fn client(key: &DeviceKey, expect: Expect, alpns: &[&[u8]]) -> Result<(rustls::ClientConfig, Seen), rustls::Error> {
    let seen = Seen::default();
    let verifier = ServerKey { expect, seen: seen.clone() };
    let resolver = rustls::client::AlwaysResolvesClientRawPublicKeys::new(certified(key)?);
    let mut config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_cert_resolver(Arc::new(resolver));
    config.alpn_protocols = alpns.iter().map(|alpn| alpn.to_vec()).collect();
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    Ok((config, seen))
}

/// A ticketer that never makes a ticket.
#[derive(Debug)]
struct NoTickets;

impl rustls::server::ProducesTickets for NoTickets {
    fn enabled(&self) -> bool {
        false
    }

    fn lifetime(&self) -> u32 {
        0
    }

    fn encrypt(&self, _plain: &[u8]) -> Option<Vec<u8>> {
        None
    }

    fn decrypt(&self, _cipher: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_round_trips_through_its_spki_and_nothing_else_reads_as_one() {
        let key = DeviceKey::generate().unwrap().public();
        let der = spki(&key);
        assert_eq!(der.len(), 44);
        assert_eq!(key_of(&der), Some(key));
        // One byte more or less, another algorithm's OID, a weak key.
        assert_eq!(key_of(&der[..43]), None);
        assert_eq!(key_of(&[der.as_slice(), &[0]].concat()), None);
        let mut x25519 = der.clone();
        x25519[8] = 0x6e;
        assert_eq!(key_of(&x25519), None);
        let mut weak = der.clone();
        weak[12..].copy_from_slice(&[0; 32]);
        assert_eq!(key_of(&weak), None);
        assert_eq!(key_of(&[]), None);
    }

    #[test]
    fn the_server_issues_no_tickets_and_takes_no_early_data() {
        let key = DeviceKey::generate().unwrap();
        let server = server(&key, &[b"yori"]).unwrap();
        assert_eq!(server.max_early_data_size, 0);
        assert_eq!(server.send_tls13_tickets, 0);
        assert!(!server.ticketer.enabled());
        let (client, _) = client(&key, Expect::Any, &[b"yori"]).unwrap();
        assert!(!client.enable_early_data);
    }
}
