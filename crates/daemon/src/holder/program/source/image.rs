use super::super::{file_name, interpreter, os};
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
    path::Path,
};

pub(in crate::holder::program) const MAX_CHECKED_ARGUMENTS: usize = 4 << 20;

#[cfg(target_os = "linux")]
pub(in crate::holder::program) fn complete_arguments(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.len() > MAX_CHECKED_ARGUMENTS || bytes.last() != Some(&0) {
        return None;
    }
    let arguments = super::super::split_nul(bytes);
    (!arguments.is_empty()).then_some(arguments)
}

/// Strictly decode macOS `KERN_PROCARGS2` bytes: a positive `argc`, non-empty
/// NUL-terminated kernel executable path, NUL padding, and exactly `argc`
/// NUL-terminated arguments without reading into the environment block.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(in crate::holder::program) fn parse_checked_procargs2(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.len() > MAX_CHECKED_ARGUMENTS {
        return None;
    }
    let (argc_bytes, rest) = bytes.split_first_chunk::<4>()?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc_bytes)).ok().filter(|&n| n > 0)?;
    let exec_end = rest.iter().position(|&b| b == 0)?;
    if exec_end == 0 {
        return None;
    }
    let mut at = exec_end + 1;
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let mut cursor = rest.get(at..)?;
    let mut arguments = Vec::with_capacity(argc.min(64));
    for _ in 0..argc {
        let nul = cursor.iter().position(|&b| b == 0)?;
        arguments.push(cursor[..nul].to_vec());
        cursor = &cursor[nul + 1..];
    }
    Some(arguments)
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::holder::program) struct FileIdentity([u64; 8]);

impl FileIdentity {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(in crate::holder::program) fn from_raw(fields: [u64; 8]) -> Self {
        Self(fields)
    }

    pub(in crate::holder::program) fn capture(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        metadata.is_file().then(|| {
            Self([
                metadata.dev(),
                metadata.ino(),
                metadata.len(),
                metadata.mtime() as u64,
                metadata.mtime_nsec() as u64,
                metadata.ctime() as u64,
                metadata.ctime_nsec() as u64,
                u64::from(metadata.mode()),
            ])
        })
    }

    fn hash(&self, hash: &mut Sha256) {
        for field in self.0 {
            hash.update(field.to_le_bytes());
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct NativeImage {
    pub(super) executable: FileIdentity,
    pub(super) arguments: Vec<Vec<u8>>,
    pub(super) script: Option<FileIdentity>,
}

impl NativeImage {
    pub(super) fn capture(pid: u32) -> Result<Self> {
        let executable = os::checked_executable(pid).context("native executable identity is unavailable")?;
        let arguments = os::checked_arguments(pid).context("complete native arguments are unavailable")?;
        ensure!(!arguments.is_empty(), "native arguments are empty");
        let path = os::executable(pid).context("the native executable is unavailable")?;
        let script = script_path(&path, &arguments)?
            .map(|path| {
                let path = Path::new(OsStr::from_bytes(&path));
                FileIdentity::capture(path).context("the native script is unavailable")
            })
            .transpose()?;
        Ok(Self { executable, arguments, script })
    }

    pub(super) fn fingerprint(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"yori-checked-native-image-v1");
        self.executable.hash(&mut hash);
        hash.update((self.arguments.len() as u64).to_le_bytes());
        for argument in &self.arguments {
            hash.update((argument.len() as u64).to_le_bytes());
            hash.update(argument);
        }
        hash.update([u8::from(self.script.is_some())]);
        if let Some(script) = &self.script {
            script.hash(&mut hash);
        }
        hash.finalize().into()
    }
}

pub(super) fn script_path(executable: &[u8], arguments: &[Vec<u8>]) -> Result<Option<Vec<u8>>> {
    let kind = interpreter::interpreter(file_name(executable)).or_else(|| interpreter::framework_python(executable));
    let Some(kind) = kind else { return Ok(None) };
    let script = interpreter::checked_script(kind, arguments).context("the interpreter script cannot be bound")?;
    ensure!(Path::new(OsStr::from_bytes(&script)).is_absolute(), "the interpreter script must be an absolute path");
    Ok(Some(script))
}
