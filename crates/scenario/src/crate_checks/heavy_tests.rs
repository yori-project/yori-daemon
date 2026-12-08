//! `.config/nextest.toml` gives a crate's heavy tests two slots by the
//! start of their names, their file's (`test(/^(watchdog|ssh)::/)`), and
//! nextest doesn't say when such a filter matches nothing: so each crate's
//! tests check that every file named there for it is one of its test
//! files, and a renamed file can't quietly lose its slots.

/// The test files (`watchdog` for `tests/watchdog.rs`) whose tests the
/// heavy-test filters in `nextest_config` name for `package`, sorted.
/// Fails on a filter for `package` of another kind.
pub fn heavy_test_files(nextest_config: &str, package: &str) -> Result<Vec<String>, String> {
    let names_package = format!("package({package})");
    let by_file = format!("package({package}) & binary(integration) & test(/^(");
    let mut named = Vec::new();
    for line in nextest_config.lines().filter(|l| l.starts_with("filter = ") && l.contains(&names_package)) {
        let Some((_, rest)) = line.split_once(&by_file) else { return Err(format!("another kind of filter: {line}")) };
        let Some((names, _)) = rest.split_once(")::/)") else {
            return Err(format!("the names end with `)::/)`: {line}"));
        };
        named.extend(names.split('|').map(str::to_string));
    }
    named.sort();
    Ok(named)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "[[profile.default.overrides]]\n\
        filter = 'package(yori-a) & binary(integration) & test(/^(watchdog|net)::/)'\n\
        threads-required = 2\n\
        filter = 'package(yori-b) & binary(integration) & test(/^(app)::/)'\n";

    #[test]
    fn the_files_named_for_a_package_are_its_own_sorted() {
        assert_eq!(heavy_test_files(CONFIG, "yori-a"), Ok(vec!["net".to_string(), "watchdog".to_string()]));
        assert_eq!(heavy_test_files(CONFIG, "yori-b"), Ok(vec!["app".to_string()]));
        assert_eq!(heavy_test_files(CONFIG, "yori-c"), Ok(vec![]));
    }

    #[test]
    fn a_filter_of_another_kind_is_refused() {
        let config = "filter = 'package(yori-a) & test(slow)'\n";
        assert!(heavy_test_files(config, "yori-a").unwrap_err().starts_with("another kind of filter"));
    }
}
