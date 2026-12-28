use super::*;

#[test]
fn chat_lineage_is_stripped_from_both_inherited_and_explicit_environment() {
    let key = super::super::program::kept_chat::EXCLUSION_ENV;
    let base = [(OsString::from(key), OsString::from("private"))];
    let extra = vec![(key.into(), "private".into()), ("VISIBLE".into(), "yes".into())];
    let (environment, _) = environment_from(base, extra);
    assert!(!environment.iter().any(|(name, _)| name == key));
    assert!(environment.iter().any(|(name, value)| name == "VISIBLE" && value == "yes"));
}

#[test]
fn another_homes_programs_folder_is_never_inherited() {
    let key = crate::programs_folder::FOLDER_VAR;
    let base = || [(OsString::from(key), OsString::from("/other/bin"))];
    let (without, _) = environment_from(base(), Vec::new());
    assert_eq!(lookup(&without, key), None);
    let (own, _) = environment_from(base(), vec![(key.into(), "/own/bin".into())]);
    assert_eq!(lookup(&own, key), Some("/own/bin".into()));
}

#[test]
fn which_yori_to_run_is_never_passed_on_even_when_asked_for() {
    let base =
        [("PATH", "/usr/bin"), ("YORI_BIN", "/scratch/yori"), ("YORI_APP_YORI", "/app/yori"), ("SHELL", "/bin/sh")]
            .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let extra = vec![("YORI_BIN".to_string(), "/asked/yori".to_string()), ("A".into(), "b".into())];
    let (env, shell) = environment_from(base, extra);
    let keys: Vec<_> = env.iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
    assert_eq!(keys, ["PATH", "SHELL", "A"]);
    assert_eq!(shell, Path::new("/bin/sh"));
}

#[test]
fn an_exec_runs_through_a_login_shell_that_can_take_its_arguments() {
    let argv = vec!["printf".to_string(), "%s|".into(), "a b".into(), "$HOME".into()];
    let built = |shell: &str| login_command(Path::new(shell), &argv);
    let posix = |shell: &str, name: &str, run: &str| {
        let mut args: Vec<String> = vec!["-l".into(), "-c".into(), run.into(), name.into()];
        args.extend(argv.iter().cloned());
        (PathBuf::from(shell), args)
    };
    for (shell, name) in [("/bin/sh", "sh"), ("/bin/dash", "dash")] {
        assert_eq!(built(shell), posix(shell, name, login_command::POSIX_RUN), "{shell}");
    }
    for (shell, name) in [("/usr/bin/bash", "bash"), ("/bin/zsh", "zsh")] {
        assert_eq!(built(shell), posix(shell, name, login_command::POSIX_EXEC_DASH_RUN), "{shell}");
    }
    let mut fish: Vec<String> = vec!["-l".into(), "-c".into(), login_command::FISH_RUN.into(), "--".into()];
    fish.extend(argv.iter().cloned());
    assert_eq!(built("/usr/bin/fish"), (PathBuf::from("/usr/bin/fish"), fish));
    // No "$@" in these: the system's sh runs it instead.
    for other in ["/usr/bin/nu", "/bin/tcsh", "/bin/csh", "/opt/elvish", ""] {
        assert_eq!(built(other), posix("/bin/sh", "sh", login_command::POSIX_RUN), "{other}");
    }
}

/// Run `argv` through `shell` as an exec does, with a clean environment; its stdout.
fn run_through(shell: &Path, argv: &[&str]) -> String {
    let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
    let (program, args) = login_command(shell, &argv);
    let out = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("HOME", "/nonexistent")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn arguments_reach_the_command_whole_through_each_shell_here() {
    let argv = ["printf", "%s|", "a b", "$HOME", "*", "'q'"];
    let want = "a b|$HOME|*|'q'|";
    assert_eq!(run_through(Path::new("/bin/sh"), &argv), want);
    assert_eq!(run_through(Path::new("/no/such/csh"), &argv), want, "an unknown shell falls back to /bin/sh");
    // fish only where it is installed.
    for fish in ["/usr/bin/fish", "/usr/local/bin/fish", "/opt/homebrew/bin/fish"] {
        if Path::new(fish).exists() {
            assert_eq!(run_through(Path::new(fish), &argv), want, "{fish}");
        }
    }
}

#[test]
fn a_command_through_a_login_shell_has_yoris_programs_first() {
    for shell in ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash", "/usr/bin/fish"] {
        if !Path::new(shell).exists() {
            continue;
        }
        let (program, args) = login_command(Path::new(shell), &["/usr/bin/env".to_string()]);
        let run = |programs: Option<&str>| {
            let mut command = std::process::Command::new(&program);
            command.args(&args).env_clear().env("HOME", "/nonexistent").env("PATH", "/usr/bin:/bin");
            command.envs(programs.map(|folder| ("YORI_PROGRAMS", folder)));
            String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
        };
        assert!(
            run(Some("/h/bin")).contains("\nPATH=/h/bin:") || run(Some("/h/bin")).starts_with("PATH=/h/bin:"),
            "{shell}"
        );
        assert!(!run(None).contains("PATH=:"), "{shell}: no empty folder, which would mean the current one");
    }
}

#[test]
fn programs_are_found_on_the_path_or_by_their_path() {
    let path = OsStr::new("/nonexistent:/bin:/usr/bin");
    let sh = resolve("sh", Path::new("/"), Some(path)).unwrap();
    assert!(sh.ends_with("sh"), "{}", sh.display());
    assert!(resolve("no-such-program-here", Path::new("/"), Some(path)).unwrap_err().to_string().contains("on PATH"));
    assert!(resolve("./nope", Path::new("/"), Some(path)).unwrap_err().to_string().contains("doesn't exist"));
    assert!(resolve("/", Path::new("/"), Some(path)).unwrap_err().to_string().contains("directory"));
    assert!(resolve("/bin/sh", Path::new("/"), None).is_ok());
}

#[test]
fn the_shell_falls_back_when_shell_isnt_executable() {
    assert_eq!(shell(Some(OsStr::new("/bin/sh"))), PathBuf::from("/bin/sh"));
    assert!(executable(&shell(Some(OsStr::new("/nonexistent/shell")))));
}
