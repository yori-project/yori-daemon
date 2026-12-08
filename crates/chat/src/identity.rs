//! The identity check MLS runs on every key it is about to trust: a chat key
//! counts only with its device key's signature.

use crate::binding::{Binding, BindingError, KeyUse, named_device};
use mls_rs::ExtensionList;
use mls_rs::IdentityProvider;
use mls_rs::identity::basic::BasicCredential;
use mls_rs::identity::{CredentialType, SigningIdentity};
use mls_rs::time::MlsTime;
use mls_rs_core::identity::MemberValidationContext;

/// Refuses any key its device didn't sign: a key package being added, the
/// members found on joining, a committer's new leaf, and the chat's
/// relay. A binding never expires, so the time isn't looked at.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BoundIdentities;

impl IdentityProvider for BoundIdentities {
    type Error = BindingError;

    fn validate_member(
        &self,
        signing_identity: &SigningIdentity,
        _timestamp: Option<MlsTime>,
        _context: MemberValidationContext<'_>,
    ) -> Result<(), BindingError> {
        Binding::from_signing_identity(signing_identity, KeyUse::Chat).map(|_| ())
    }

    fn validate_external_sender(
        &self,
        signing_identity: &SigningIdentity,
        _timestamp: Option<MlsTime>,
        _extensions: Option<&ExtensionList>,
    ) -> Result<(), BindingError> {
        Binding::from_signing_identity(signing_identity, KeyUse::Relay).map(|_| ())
    }

    /// A member is its device: one device is in a chat once.
    fn identity(
        &self,
        signing_identity: &SigningIdentity,
        _extensions: &ExtensionList,
    ) -> Result<Vec<u8>, BindingError> {
        named_device(signing_identity).map(Vec::from)
    }

    /// The library asks this for every commit that replaces the
    /// committer's leaf, not only for one made from outside: the leaf
    /// must stay the same device's. Its chat key may change.
    fn valid_successor(
        &self,
        predecessor: &SigningIdentity,
        successor: &SigningIdentity,
        _extensions: &ExtensionList,
    ) -> Result<bool, BindingError> {
        Ok(named_device(predecessor)? == named_device(successor)?)
    }

    fn supported_types(&self) -> Vec<CredentialType> {
        vec![BasicCredential::credential_type()]
    }
}
