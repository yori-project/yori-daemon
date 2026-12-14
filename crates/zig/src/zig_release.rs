//! Which Zig tarball a system takes, and where to try downloading it from
//! (Zig's download).

/// Where ziglang.org lists its community mirrors, one base URL per line.
pub const MIRROR_LIST_URL: &str = "https://ziglang.org/download/community-mirrors.txt";

/// ziglang.org's own downloads, tried last, as it asks of automated tools.
const ZIGLANG_DOWNLOADS: &str = "https://ziglang.org/download";

/// Told to each mirror, as ziglang.org asks, so it can see who fetches.
const SOURCE_QUERY: &str = "source=yori-vt";

/// A system Zig is pinned for.
pub struct ZigSystem {
    arch: &'static str,
    os: &'static str,
}

impl ZigSystem {
    /// The system Rust calls `arch` and `os` (`std::env::consts`' words).
    pub fn new(arch: &str, os: &str) -> Result<ZigSystem, String> {
        let arch = match arch {
            "x86_64" => "x86_64",
            "aarch64" => "aarch64",
            other => return Err(format!("Zig isn't pinned for {other}: set YORI_ZIG to a Zig binary")),
        };
        let os = match os {
            "linux" => "linux",
            "macos" => "macos",
            "windows" => "windows",
            other => return Err(format!("Zig isn't pinned for {other}: set YORI_ZIG to a Zig binary")),
        };
        Ok(ZigSystem { arch, os })
    }

    /// The archive's file name, as ziglang.org and every mirror name it
    /// (`.zip` on Windows, `.tar.xz` on Linux and macOS).
    pub fn tarball(&self, version: &str) -> String {
        let ext = if self.os == "windows" { "zip" } else { "tar.xz" };
        format!("zig-{}-{}-{version}.{ext}", self.arch, self.os)
    }

    /// The Zig executable's file name inside the unpacked archive.
    pub fn binary_name(&self) -> &'static str {
        if self.os == "windows" { "zig.exe" } else { "zig" }
    }

    /// The key its SHA-256 is pinned under in `zig.env`.
    pub fn checksum_key(&self) -> String {
        format!("ZIG_SHA256_{}_{}", self.arch.to_uppercase(), self.os.to_uppercase())
    }
}

/// A server to try for Zig's files.
pub enum ZigServer {
    /// A community mirror: `<base>/<file>?source=yori-vt`.
    Mirror(String),
    /// The one server `ZIG_MIRROR` names: `<base>/<file>`.
    Own(String),
    /// ziglang.org itself: `<downloads>/<version>/<file>`.
    Ziglang,
}

impl ZigServer {
    /// Where this server keeps `file` of Zig `version`.
    pub fn url(&self, version: &str, file: &str) -> String {
        match self {
            ZigServer::Mirror(base) => format!("{base}/{file}?{SOURCE_QUERY}"),
            ZigServer::Own(base) => format!("{base}/{file}"),
            ZigServer::Ziglang => format!("{ZIGLANG_DOWNLOADS}/{version}/{file}"),
        }
    }
}

/// The mirrors in ziglang.org's list (`text`): its HTTPS lines, a blank or
/// any other line dropped.
pub fn mirror_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("https://"))
        .map(|line| line.trim_end_matches('/').to_string())
        .collect()
}

/// The servers to try, in order: `ZIG_MIRROR` alone when set, else the
/// mirrors in the order given, then ziglang.org.
pub fn servers_to_try(mirrors: Vec<String>, zig_mirror: Option<String>) -> Vec<ZigServer> {
    if let Some(own) = zig_mirror.filter(|m| !m.is_empty()) {
        return vec![ZigServer::Own(own.trim_end_matches('/').to_string())];
    }
    mirrors.into_iter().map(ZigServer::Mirror).chain([ZigServer::Ziglang]).collect()
}

#[cfg(test)]
#[path = "tests/zig_release.rs"]
mod tests;
