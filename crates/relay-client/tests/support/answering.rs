//! A box on the path that answers a machine's QUIC in a relay's stead, as
//! anything between a machine and its relay can: by refusing every
//! connection, or by showing a certificate of the relay's name, under its
//! authority, past its dates.

use std::net::UdpSocket;
use std::sync::Arc;
use yori_relay_protocol::major::{SPOKEN, quic_names};
use yori_test_relay::certificates::Certificates;

/// What the box answers a machine's QUIC with.
#[derive(Clone, Copy, Debug)]
pub enum Answers {
    /// QUIC's refusal, to every connection.
    Refusing,
    /// A certificate for the relay's name, under `certificates`'
    /// authority, past its dates.
    Expired,
}

/// The box on `socket`, answering as `answers` says, with a certificate
/// under `certificates`' authority. It answers until the endpoint is
/// dropped.
pub fn answering(socket: UdpSocket, certificates: &Certificates, answers: Answers) -> quinn::Endpoint {
    let expired = certificates.expired();
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![expired.certificate_der()], expired.key_der())
        .unwrap();
    tls.alpn_protocols = quic_names(&SPOKEN);
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
    let server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    let runtime = quinn::default_runtime().unwrap();
    let endpoint = quinn::Endpoint::new(quinn::EndpointConfig::default(), Some(server), socket, runtime).unwrap();
    tokio::spawn(answer(endpoint.clone(), answers));
    endpoint
}

/// Answer every connection that comes to `endpoint` as `answers` says.
async fn answer(endpoint: quinn::Endpoint, answers: Answers) {
    while let Some(incoming) = endpoint.accept().await {
        match answers {
            Answers::Refusing => incoming.refuse(),
            Answers::Expired => drop(tokio::spawn(incoming.into_future())),
        }
    }
}
