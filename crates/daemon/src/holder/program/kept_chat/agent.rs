//! The shipped agents' interactive forms. No command or argument from a report is executed.

use super::ForkOrigin;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(crate) struct Agent {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) resume: String,
    pub(crate) picker: bool,
    fork: Option<Fork>,
    with_id: Vec<String>,
    interactive: Vec<String>,
    #[serde(default)]
    prompt: Vec<String>,
    #[serde(default)]
    strip_options: Vec<String>,
}

#[derive(Deserialize)]
struct Fork {
    option: String,
    suffix: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    agent: Vec<Agent>,
}

static CATALOG: LazyLock<Catalog> =
    LazyLock::new(|| toml::from_str(include_str!("agents.toml")).expect("the shipped agent forms are tested"));

pub(crate) fn named(command: &str) -> Option<&'static Agent> {
    CATALOG.agent.iter().find(|a| a.command == command)
}

pub(crate) fn known(id: &str) -> Option<&'static Agent> {
    CATALOG.agent.iter().find(|a| a.id == id)
}

pub(super) enum Interactive {
    Unidentified,
    Exact(String),
    Fork(ForkOrigin),
}

impl Agent {
    /// Build only the native form recognised by this descriptor.
    pub(super) fn fork_command(&self, program: String, id: &str) -> Option<Vec<String>> {
        let fork = self.fork.as_ref()?;
        let mut command = vec![program, fork.option.clone(), id.into()];
        command.extend(fork.suffix.clone());
        Some(command)
    }

    /// Match the complete argument list, both at launch and in a foreground probe.
    pub(super) fn origin(&self, args: &[impl AsRef<[u8]>]) -> Option<ForkOrigin> {
        let fork = self.fork.as_ref()?;
        let [option, id, rest @ ..] = self.strip_leading_options(args) else { return None };
        if option.as_ref() != fork.option.as_bytes()
            || !rest.iter().map(AsRef::as_ref).eq(fork.suffix.iter().map(String::as_bytes))
        {
            return None;
        }
        ForkOrigin::parse(std::str::from_utf8(id.as_ref()).ok()?)
    }

    /// A fork's argument names its parent, never its own chat.
    pub(super) fn interactive(&self, args: &[Vec<u8>]) -> Option<Interactive> {
        if let Some(origin) = self.origin(args) {
            return Some(Interactive::Fork(origin));
        }
        self.ordinary(args)
    }

    fn ordinary(&self, args: &[Vec<u8>]) -> Option<Interactive> {
        let stripped = self.strip_leading_options(args);
        let rest = self.strip_prompt(stripped).unwrap_or(stripped);
        let with_prompt = rest.len() < stripped.len();
        match rest {
            [] => Some(Interactive::Unidentified),
            [arg] if !with_prompt => self.accepts_solo_flag(flag(arg)?).then_some(Interactive::Unidentified),
            [arg, value] => self.exact_id(flag(arg)?, flag(value)?, with_prompt).map(Interactive::Exact),
            _ => None,
        }
    }

    /// Strip leading `[option, value]` launch options declared in `strip_options`.
    fn strip_leading_options<'a, T: AsRef<[u8]>>(&self, mut args: &'a [T]) -> &'a [T] {
        while let [opt, val, rest @ ..] = args {
            let opt = flag(opt.as_ref());
            let val = val.as_ref();
            if opt.is_some_and(|o| self.strip_options.iter().any(|allowed| allowed == o))
                && !val.is_empty()
                && !val.starts_with(b"-")
            {
                args = rest;
            } else {
                break;
            }
        }
        args
    }

    fn accepts_solo_flag(&self, option: &str) -> bool {
        self.interactive.iter().any(|v| v == option) || (self.picker && option == self.resume)
    }

    fn exact_id(&self, option: &str, value: &str, with_prompt: bool) -> Option<String> {
        let allowed = self.with_id.iter().any(|v| v == option) || (!with_prompt && option == self.resume);
        allowed.then(|| uuid(value)).flatten()
    }

    /// Strip a trailing guarded initial prompt (`[...prompt, <non-empty>]`).
    fn strip_prompt<'a>(&self, args: &'a [Vec<u8>]) -> Option<&'a [Vec<u8>]> {
        let prefix = self.prompt.len();
        if prefix == 0 || args.len() <= prefix {
            return None;
        }
        let split = args.len() - prefix - 1;
        let matches = self.prompt.iter().zip(&args[split..split + prefix]).all(|(want, got)| flag(got) == Some(want));
        (matches && !args[args.len() - 1].is_empty()).then_some(&args[..split])
    }
}

fn flag(arg: &[u8]) -> Option<&str> {
    std::str::from_utf8(arg).ok()
}

/// A canonical UUID is a single literal argument, never a flag or session name.
pub(super) fn uuid(value: &str) -> Option<String> {
    let valid = value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    valid.then(|| value.to_ascii_lowercase())
}
