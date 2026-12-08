//! Certificates made for a test: an authority of its own, and certificates
//! under it for the test relay's name. A machine checks the relay by its
//! pin, or by name with the authority as its root.

use rustls::RootCertStore;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::sync::Arc;
use yori_relay_protocol::pin::{self, Pin};

/// The name the test relay's certificates are for.
pub const NAME: &str = "localhost";

/// A certificate authority made for a test, and a certificate under it
/// for [`NAME`]: what a test relay shows unless told otherwise.
pub struct Certificates {
    authority: rcgen::Certificate,
    authority_params: rcgen::CertificateParams,
    authority_key: rcgen::KeyPair,
    /// What the relay shows.
    pub shown: Shown,
}

/// A certificate and its key, in PEM, as a relay is given them.
#[derive(Clone, Debug)]
pub struct Shown {
    pub certificate: String,
    pub key: String,
    /// The pin of the certificate's key: what a machine that checks the
    /// relay by its pin is given.
    pub pin: Pin,
}

impl Shown {
    /// The certificate, as a TLS server of a test's own shows it.
    pub fn certificate_der(&self) -> CertificateDer<'static> {
        CertificateDer::from_pem_slice(self.certificate.as_bytes()).expect("a certificate made here")
    }

    /// Its key, as a TLS server of a test's own holds it.
    pub fn key_der(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::from_pem_slice(self.key.as_bytes()).expect("a key made here")
    }
}

impl Certificates {
    pub fn new() -> Certificates {
        let authority_key = rcgen::KeyPair::generate().unwrap();
        let mut authority_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        authority_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority = authority_params.self_signed(&authority_key).unwrap();
        let shown = under(&authority_params, &authority_key, for_the_name());
        Certificates { authority, authority_params, authority_key, shown }
    }

    /// Another certificate for [`NAME`] under this authority, with a key
    /// of its own: what a proxy that reads encrypted traffic shows.
    pub fn another(&self) -> Shown {
        under(&self.authority_params, &self.authority_key, for_the_name())
    }

    /// A certificate for [`NAME`] under this authority whose dates are
    /// past: as an expired one, or one shown to a machine whose clock is
    /// wrong. A relay shows what it is given, with no look at its dates.
    pub fn expired(&self) -> Shown {
        let mut params = for_the_name();
        (params.not_before, params.not_after) = (rcgen::date_time_ymd(2020, 1, 1), rcgen::date_time_ymd(2021, 1, 1));
        under(&self.authority_params, &self.authority_key, params)
    }

    /// The roots that vouch for its certificates: the test's authority.
    pub fn roots(&self) -> Arc<RootCertStore> {
        let mut roots = RootCertStore::empty();
        roots.add(self.authority.der().clone()).unwrap();
        Arc::new(roots)
    }
}

impl Default for Certificates {
    fn default() -> Self {
        Certificates::new()
    }
}

/// A certificate's parameters for [`NAME`], valid from now on.
fn for_the_name() -> rcgen::CertificateParams {
    rcgen::CertificateParams::new(vec![NAME.to_string()]).unwrap()
}

/// A certificate as `params` say, with a key of its own, that the
/// authority made with `authority_params` and `authority_key` vouches for.
fn under(
    authority_params: &rcgen::CertificateParams,
    authority_key: &rcgen::KeyPair,
    params: rcgen::CertificateParams,
) -> Shown {
    let issuer = rcgen::Issuer::from_params(authority_params, authority_key);
    let key = rcgen::KeyPair::generate().unwrap();
    let certificate = params.signed_by(&key, &issuer).unwrap();
    let pin = pin::of(certificate.der()).unwrap();
    Shown { certificate: certificate.pem(), key: key.serialize_pem(), pin }
}
