//! A machine's trust store and device key: whom it lets in and dials, no trace
//! of someone removed, and no secret in its logs.

use super::Machine;
use anyhow::{Context as _, Result, bail};

impl Machine {
    /// Its trust store as its daemon last wrote it, read without changing
    /// anything (a damaged one is an error here, never moved aside).
    pub fn trust_store(&self) -> Result<yori_net::Trust> {
        let path = yori_net::trust::trust_file(&self.0.home);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(yori_net::Trust::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        match yori_net::Trust::decode(&bytes)? {
            yori_net::trust::Decoded::Trust(t) => Ok(t),
            other => bail!("{}'s trust store can't be read here: {other:?}", self.0.name),
        }
    }

    /// Its `trust.json` lets in exactly `devices` as owners of it (by their
    /// keys), added by pairing, and no member.
    pub async fn lets_in_exactly(&self, devices: &[&Machine]) -> Result<()> {
        let names: Vec<&str> = devices.iter().map(|m| m.name()).collect();
        let what = match names.as_slice() {
            [] => "lets nobody in (its trust.json trusts no device or member)".to_string(),
            names => format!("lets in exactly {} as owners, paired (its trust.json)", names.join(", ")),
        };
        let result = (|| {
            let t = self.trust_store()?;
            let mut want = Vec::new();
            for d in devices {
                want.push(d.device_key()?.public());
            }
            let have: Vec<_> = t.devices.iter().map(|d| d.key).collect();
            if have.len() != want.len() || want.iter().any(|k| !have.contains(k)) {
                let names: Vec<String> =
                    t.devices.iter().map(|d| format!("{} ({})", d.name, d.key.fingerprint().short())).collect();
                bail!("{}'s trust.json trusts as devices: [{}]", self.0.name, names.join(", "));
            }
            if let Some(d) = t.devices.iter().find(|d| d.added != yori_net::trust::Added::Pair) {
                bail!("{} is trusted on {}, but wasn't added by pairing", d.name, self.0.name);
            }
            if !t.members.is_empty() {
                bail!("{}'s trust.json has {} members", self.0.name, t.members.len());
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Its `trust.json` dials exactly `machines`, each as an owner of it.
    pub async fn dials_exactly(&self, machines: &[&Machine]) -> Result<()> {
        let names: Vec<&str> = machines.iter().map(|m| m.name()).collect();
        let what = match names.as_slice() {
            [] => "dials no machine (its trust.json has no machines: no entry to dial back)".to_string(),
            names => format!("dials exactly {}, as an owner of each (its trust.json)", names.join(", ")),
        };
        let result = (|| {
            let t = self.trust_store()?;
            let mut want = Vec::new();
            for m in machines {
                want.push(m.device_key()?.public());
            }
            let have: Vec<_> = t.machines.iter().map(|m| m.key).collect();
            if have.len() != want.len() || want.iter().any(|k| !have.contains(k)) {
                let names: Vec<String> =
                    t.machines.iter().map(|m| format!("{} ({})", m.name, m.key.fingerprint().short())).collect();
                bail!("{}'s trust.json dials: [{}]", self.0.name, names.join(", "));
            }
            if let Some(m) = t.machines.iter().find(|m| m.gives != yori_net::trust::Gives::Owner) {
                bail!("{} dials {} for less than an owner's grant", self.0.name, m.name);
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Nothing in its trust store names `key` (`who`'s): not as a device,
    /// a member, nor a machine it dials.
    pub async fn has_no_trace_of(&self, who: &str, key: yori_net::PublicKey) -> Result<()> {
        let result = (|| {
            let t = self.trust_store()?;
            if t.device(&key).is_some() || t.member(&key).is_some() || t.machine(&key).is_some() {
                bail!("{}'s trust.json holds {who}'s key ({})", self.0.name, key.fingerprint().short());
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, format!("has no trace of {who}'s key in its trust.json"), result)
    }

    /// Its daemon's log holds none of `codes` (as shown, `482 · 913`, or as
    /// six digits on their own) and nothing of its private key, in any
    /// form (a line of its PEM, hex, base32, base64).
    pub async fn logged_no_secrets(&self, codes: &[String]) -> Result<()> {
        let result = (|| {
            let log = std::fs::read_to_string(self.0.home.join("daemon.log")).unwrap_or_default();
            for code in codes {
                let digits: String = code.chars().filter(char::is_ascii_digit).collect();
                if log.contains(code.as_str()) || six_digits_alone(&log, &digits) {
                    bail!("{}'s log holds a pairing code", self.0.name);
                }
            }
            let pem = std::fs::read_to_string(yori_net::key::key_file(&self.0.home))?;
            let body: Vec<&str> = pem.lines().filter(|l| !l.starts_with('-') && !l.is_empty()).collect();
            let der = data_encoding::BASE64.decode(body.concat().as_bytes()).context("reading the device key's PEM")?;
            let seed = der.get(der.len().saturating_sub(32)..).unwrap_or_default();
            let forms = [
                data_encoding::HEXLOWER.encode(seed),
                data_encoding::HEXUPPER.encode(seed),
                data_encoding::BASE32_NOPAD.encode(seed).to_ascii_lowercase(),
                data_encoding::BASE32_NOPAD.encode(seed),
                data_encoding::BASE64.encode(seed),
            ];
            if body.iter().any(|l| l.len() >= 16 && log.contains(l)) {
                bail!("{}'s log holds its private key (a line of its PEM)", self.0.name);
            }
            if forms.iter().any(|f| log.contains(f.as_str())) {
                bail!("{}'s log holds its private key", self.0.name);
            }
            Ok(())
        })();
        let what = "logged no pairing code and nothing of its private key".to_string();
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Its device key, as its daemon made it in its home (never made here).
    pub fn device_key(&self) -> Result<yori_net::DeviceKey> {
        let file = yori_net::key::key_file(&self.0.home);
        if !file.exists() {
            bail!("{} has no device key yet ({} is missing)", self.0.name, file.display());
        }
        match yori_net::key::load_or_make(&self.0.home)? {
            yori_net::key::KeyFile::Read(k) | yori_net::key::KeyFile::Made(k) => Ok(k),
            yori_net::key::KeyFile::Unreadable(why) => bail!("{}'s device key can't be read: {why}", self.0.name),
        }
    }
}

/// `digits` in `text` with no letter or digit either side.
fn six_digits_alone(text: &str, digits: &str) -> bool {
    let bytes = text.as_bytes();
    let alone = |b: Option<&u8>| b.is_none_or(|b| !b.is_ascii_alphanumeric());
    text.match_indices(digits)
        .any(|(start, d)| alone(start.checked_sub(1).and_then(|s| bytes.get(s))) && alone(bytes.get(start + d.len())))
}
