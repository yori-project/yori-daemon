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
    ensure!(!last.is_empty(), "expected a line or column after the final colon");
    if !numeric(last) {
        return Ok(path);
    }
    let (name, range) = match base.rsplit_once(':') {
        Some((name, range)) if has_column(base, range, last)? => {
            file.column = Some(last.parse().context("invalid column")?);
            (name, range)
        }
        _ => (base, last),
    };
    apply_range(file, range)?;
    Ok(name)
}

fn has_column(base: &str, range: &str, last: &str) -> Result<bool> {
    // An existing base takes the final number as its line, even when its name ends in digits.
    Ok(numeric(range) && last.bytes().all(|b| b.is_ascii_digit()) && !absolute(base)?.try_exists()?)
}

fn apply_range(file: &mut OpenFile, range: &str) -> Result<()> {
    let line = if let Some((line, end)) = range.split_once('-') {
        file.end_line = Some(end.parse().context("invalid end line")?);
        line
    } else {
        range
    };
    file.line = Some(line.parse().context("invalid line")?);
    Ok(())
}

fn numeric(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

pub(crate) fn changes(path: String, placement: OpenPlacement, focus: Option<bool>) -> Result<OpenInApp> {
    let path = absolute(&path)?;
    let (folder, file) = if path.is_dir() {
        (path, None)
    } else {
        let mut folder = path.parent().context("file has no parent folder")?;
        while !folder.try_exists()? {
            folder = folder.parent().context("no existing parent folder")?;
        }
        ensure!(folder.is_dir(), "expected a parent folder");
        (folder.to_owned(), Some(utf8(path)?))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_colon_requires_a_position() {
        let why = file("file:12:".into(), OpenPlacement::Tab, None).unwrap_err();
        assert!(why.to_string().contains("column"), "{why}");
    }

    #[test]
    fn deleted_file_selection_keeps_its_path_when_its_folder_is_also_gone() {
        let deleted = "/bin/missing-folder/deleted-file";
        let expected = OpenChanges { folder: "/bin".into(), file: Some(deleted.into()), ..Default::default() };
        assert_eq!(changes(deleted.into(), OpenPlacement::Unspecified, None).unwrap(), OpenInApp::Changes(expected));
    }
}
