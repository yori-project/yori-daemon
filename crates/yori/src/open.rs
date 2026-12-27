//! CLI path resolution and how both interfaces describe an open.

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use yori_client::{OpenChanges, OpenFile, OpenInApp, OpenPlacement};

pub(crate) type Resolve = fn(String, OpenPlacement, Option<bool>) -> Result<OpenInApp>;

pub(crate) fn file(path: String, placement: OpenPlacement, focus: Option<bool>) -> Result<OpenInApp> {
    let mut f = OpenFile { placement, focus, ..Default::default() };
    let literal = absolute(&path)?;
    let name = if literal.try_exists()? { path.as_str() } else { position(&path, &mut f)? };
    f.path = utf8(absolute(name)?)?;
    Ok(OpenInApp::File(f))
}

fn position<'a>(path: &'a str, file: &mut OpenFile) -> Result<&'a str> {
    let Some((base, last)) = path.rsplit_once(':') else { return Ok(path) };
    let (name, range) = match base.rsplit_once(':') {
        Some((name, range)) if numeric(range) && last.bytes().all(|b| b.is_ascii_digit()) => {
            file.column = Some(last.parse()?);
            (name, range)
        }
        _ if numeric(last) => (base, last),
        _ => return Ok(path),
    };
    apply_range(file, range)?;
    Ok(name)
}

fn apply_range(file: &mut OpenFile, range: &str) -> Result<()> {
    let line = if let Some((line, end)) = range.split_once('-') {
        file.end_line = Some(end.parse()?);
        line
    } else {
        range
    };
    file.line = Some(line.parse()?);
    Ok(())
}

fn numeric(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

pub(crate) fn changes(path: String, placement: OpenPlacement, focus: Option<bool>) -> Result<OpenInApp> {
    let path = absolute(&path)?;
    let (folder, file) = if path.is_file() {
        (path.parent().context("file has no parent folder")?.to_owned(), Some(utf8(path)?))
    } else {
        (path, None)
    };
    Ok(OpenInApp::Changes(OpenChanges { folder: utf8(folder)?, file, placement, focus }))
}

fn absolute(path: &str) -> Result<PathBuf> {
    ensure!(!path.is_empty(), "expected a path");
    Ok(std::path::absolute(Path::new(path))?)
}

fn utf8(path: PathBuf) -> Result<String> {
    path.into_os_string().into_string().map_err(|_| anyhow::anyhow!("the path isn't UTF-8"))
}

pub(crate) fn message(count: u32) -> String {
    match count {
        0 => "no Yori app is currently listening".into(),
        1 => "told 1 app, opening unconfirmed".into(),
        _ => format!("told {count} apps, opening unconfirmed"),
    }
}

pub(crate) fn report(count: u32) -> Value {
    json!({"delivered_to":count,"message":message(count),"delivery":"told, not confirmed opened"})
}
