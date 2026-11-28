//! Translate a host compilation database into the container's `/workspace`, optionally
//! keeping only the translation units named by an allowlist.
use aho_corasick::AhoCorasick;
use caseless::{Caseless, default_case_fold_str};
use regex::{Regex, RegexBuilder};
use serde_json::value::{RawValue, to_raw_value};
use std::{borrow::Cow, collections::BTreeMap, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterError {
    InvalidJson,
    InvalidAllowlist,
    AmbiguousAllowlist,
    InvalidRoot,
}
impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidJson => "compilation database must be a JSON array of objects",
            Self::InvalidAllowlist => "allowed-source manifest must be a JSON array of strings",
            Self::AmbiguousAllowlist => "ambiguous Windows allowed-source names",
            Self::InvalidRoot => "host root must be an absolute path",
        })
    }
}
impl std::error::Error for FilterError {}

/// One entry. Fields borrow the input as raw JSON unless rewritten, so unknown fields
/// and numbers round-trip exactly.
#[derive(Debug, serde::Serialize)]
#[serde(transparent)]
pub struct Command<'a> {
    fields: BTreeMap<String, Cow<'a, RawValue>>,
}
impl<'de> serde::Deserialize<'de> for Command<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let fields: BTreeMap<String, &'de RawValue> =
            serde::Deserialize::deserialize(deserializer)?;
        Ok(Self {
            fields: fields
                .into_iter()
                .map(|(key, value)| (key, Cow::Borrowed(value)))
                .collect(),
        })
    }
}
impl Command<'_> {
    fn string(&self, key: &str) -> Option<String> {
        serde_json::from_str(self.fields.get(key)?.get()).ok()
    }
    fn set(&mut self, key: &str, value: Box<RawValue>) {
        self.fields.insert(key.into(), Cow::Owned(value));
    }
    fn set_string(&mut self, key: &str, value: &str) {
        self.set(key, to_raw_value(value).expect("a string serializes"));
    }
}

pub fn parse_commands(bytes: &[u8]) -> Result<Vec<Command<'_>>, FilterError> {
    serde_json::from_slice(bytes).map_err(|_| FilterError::InvalidJson)
}
pub fn parse_allowlist(bytes: &[u8]) -> Result<Vec<String>, FilterError> {
    serde_json::from_slice(bytes).map_err(|_| FilterError::InvalidAllowlist)
}
pub fn serialize(commands: &[Command<'_>]) -> Vec<u8> {
    serde_json::to_vec(commands).expect("raw JSON serializes")
}

/// A drive-letter or UNC path.
fn windows(value: &str) -> bool {
    let b = value.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\'))
        || value.starts_with("\\\\")
}
fn normalize(value: &str) -> String {
    let double = value.starts_with("//") && !value.starts_with("///");
    let absolute = value.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in value.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if !absolute => parts.push(part),
            ".." => {}
            _ => parts.push(part),
        }
    }
    let prefix = if double {
        "//"
    } else if absolute {
        "/"
    } else {
        ""
    };
    let result = format!("{prefix}{}", parts.join("/"));
    if result.is_empty() {
        ".".into()
    } else {
        result
    }
}
fn normalize_windows(value: &str) -> String {
    let value = value.replace('\\', "/");
    if value.as_bytes().get(1) == Some(&b':') {
        format!("{}{}", &value[..2], normalize(&value[2..]))
    } else {
        normalize(&value)
    }
}
/// `value` as an absolute `/workspace` path, if it lies under the host root.
fn workspace_path(value: &str, root: &str, win: bool) -> Option<String> {
    let value_slash = if win {
        value.replace('\\', "/")
    } else {
        value.to_string()
    };
    if value_slash == "/workspace" || value_slash.starts_with("/workspace/") {
        let result = normalize(&value_slash);
        return (result == "/workspace" || result.starts_with("/workspace/")).then_some(result);
    }
    let (root, candidate) = if win {
        if !windows(value) {
            return None;
        }
        (normalize_windows(root), normalize_windows(value))
    } else {
        if !value.starts_with('/') {
            return None;
        }
        (normalize(root), normalize(value))
    };
    let root = root.trim_end_matches('/');
    let same = |a: &str, b: &str| {
        if win {
            a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    };
    if same(root, &candidate) {
        return Some("/workspace".into());
    }
    // Compare path components, not byte offsets: lowercasing can expand Unicode characters.
    let roots: Vec<&str> = root.split('/').collect();
    let candidates: Vec<&str> = candidate.split('/').collect();
    if roots.len() >= candidates.len() || !roots.iter().zip(&candidates).all(|(a, b)| same(a, b)) {
        return None;
    }
    Some(format!(
        "/workspace/{}",
        candidates[roots.len()..].join("/")
    ))
}
/// The entry's source file relative to the workspace.
fn source_relative(command: &Command<'_>, root: &str, win: bool) -> Option<String> {
    let source = command.string("file")?;
    let mapped = workspace_path(&source, root, win).or_else(|| {
        if source.starts_with('/') || windows(&source) {
            return None;
        }
        let base = workspace_path(&command.string("directory")?, root, win)?;
        Some(normalize(&format!("{base}/{}", source.replace('\\', "/"))))
    })?;
    mapped.strip_prefix("/workspace/").map(str::to_string)
}

/// Replaces host-root path prefixes inside free-form argument text.
struct Rewriter {
    prefixes: Vec<Regex>,
    joined_flag: Regex,
    win: bool,
}
impl Rewriter {
    fn new(root: &str, win: bool) -> Result<Self, FilterError> {
        let mut variants = vec![root.to_string()];
        if win {
            variants.extend([root.replace('\\', "/"), root.replace('/', "\\")]);
        } else {
            variants.push(root.replace(' ', "\\ "));
        }
        variants.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
        variants.dedup();
        let prefixes = variants
            .iter()
            .map(|s| {
                RegexBuilder::new(&regex::escape(s))
                    .case_insensitive(win)
                    .build()
                    .map_err(|_| FilterError::InvalidRoot)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            prefixes,
            joined_flag: Regex::new(r"(?:^|\s)-[A-Za-z][A-Za-z0-9_-]*$").expect("fixed regex"),
            win,
        })
    }
    /// `single` treats the value as one argument; otherwise it is a shell-like command line.
    fn rewrite(&self, value: &str, single: bool) -> String {
        let mut value = value.to_string();
        for prefix in &self.prefixes {
            let mut out = String::new();
            let mut cursor = 0;
            for m in prefix.find_iter(&value) {
                if m.start() < cursor {
                    continue;
                }
                let after = value[m.end()..].chars().next();
                if after
                    .is_some_and(|c| !matches!(c, '\\' | '/' | '"' | '\'') && !c.is_whitespace())
                {
                    continue;
                }
                let before = &value[..m.start()];
                let previous = before.chars().next_back();
                if previous.is_some_and(|c| !" \t\n\r\"'=,:".contains(c))
                    && !self.joined_flag.is_match(before)
                {
                    continue;
                }
                let quote = previous.filter(|c| matches!(c, '\'' | '"'));
                let mut end = m.end();
                let mut previous_char = previous;
                for c in value[m.end()..].chars() {
                    if quote.is_some_and(|q| c == q)
                        || (quote.is_none()
                            && !single
                            && (matches!(c, '\'' | '"')
                                || (c.is_whitespace() && previous_char != Some('\\'))))
                    {
                        break;
                    }
                    end += c.len_utf8();
                    previous_char = Some(c);
                }
                out.push_str(&value[cursor..m.start()]);
                out.push_str("/workspace");
                let suffix = &value[m.end()..end];
                if self.win {
                    out.push_str(&suffix.replace('\\', "/"));
                } else {
                    out.push_str(suffix);
                }
                cursor = end;
            }
            out.push_str(&value[cursor..]);
            value = out;
        }
        value
    }
}

/// On Windows hosts, respell source references from `old` to the allowlist's canonical `new`.
fn canonicalize(value: String, rename: Option<(&str, &str)>, win: bool) -> String {
    let Some((old, new)) = rename.filter(|_| win) else {
        return value;
    };
    let value = replace_windows_source(
        value,
        &format!("/workspace/{old}"),
        &format!("/workspace/{new}"),
    );
    replace_windows_source(value, old, new)
}

fn windows_fold(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\\' { '/' } else { c })
        .default_case_fold()
        .collect()
}

/// Maps offsets in the folded text back to the original text.
#[derive(Clone)]
struct FoldPosition<'a> {
    chars: std::str::CharIndices<'a>,
    folded: usize,
    original: usize,
}
impl FoldPosition<'_> {
    fn advance(&mut self, target: usize) -> Option<usize> {
        while self.folded < target {
            let (index, c) = self.chars.next()?;
            self.original = index + c.len_utf8();
            self.folded += std::iter::once(if c == '\\' { '/' } else { c })
                .default_case_fold()
                .map(char::len_utf8)
                .sum::<usize>();
        }
        (self.folded == target).then_some(self.original)
    }
}

/// Replace whole-path occurrences of `old` (full Unicode case folding, either separator).
fn replace_windows_source(value: String, old: &str, new: &str) -> String {
    let folded = windows_fold(&value);
    let needle = windows_fold(old);
    if folded == needle {
        return new.to_string();
    }
    if needle.is_empty() || !folded.contains(&needle) {
        return value;
    }
    let matcher = AhoCorasick::new([&needle]).expect("one literal pattern");
    let mut start_position = FoldPosition {
        chars: value.char_indices(),
        folded: 0,
        original: 0,
    };
    let mut end_position = start_position.clone();
    let mut cursor = 0;
    let mut result = String::new();
    for found in matcher.find_overlapping_iter(&folded) {
        let original_start = start_position.advance(found.start());
        let original_end = end_position.advance(found.end());
        if let (Some(from), Some(to)) = (original_start, original_end) {
            if from < cursor {
                continue;
            }
            let previous = value[..from].chars().next_back();
            let next = value[to..].chars().next();
            if !previous.is_some_and(|c| c.is_ascii_alphanumeric() || "_./\\".contains(c))
                && !next.is_some_and(|c| !c.is_whitespace() && !matches!(c, '\'' | '"'))
            {
                result.push_str(&value[cursor..from]);
                result.push_str(new);
                cursor = to;
            }
        }
    }
    result.push_str(&value[cursor..]);
    result
}

const FLAGS: [&str; 9] = [
    "-include",
    "-idirafter",
    "-isystem",
    "-iquote",
    "-imacros",
    "-iframework",
    "-I",
    "-F",
    "-o",
];
/// Windows: forward slashes in path arguments, including joined path flags.
fn normalize_argument(value: String) -> String {
    if !value.contains('\\') || windows(&value) {
        return value;
    }
    for flag in FLAGS {
        if let Some(rest) = value.strip_prefix(flag).filter(|s| !s.is_empty()) {
            return format!("{flag}{}", rest.replace('\\', "/"));
        }
    }
    if value.starts_with('-') {
        value
    } else {
        value.replace('\\', "/")
    }
}
/// Windows: forward slashes in joined path flags inside a command line.
fn normalize_command(value: String) -> String {
    let pattern =
        Regex::new(r#"-(?:include|idirafter|isystem|iquote|imacros|iframework|I|F|o)[^\s"']+"#)
            .expect("fixed regex");
    let mut output = String::new();
    let mut cursor = 0;
    for m in pattern.find_iter(&value) {
        if value[..m.start()]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
        {
            continue;
        }
        output.push_str(&value[cursor..m.start()]);
        output.push_str(&m.as_str().replace('\\', "/"));
        cursor = m.end();
    }
    output.push_str(&value[cursor..]);
    output
}

/// Translate every entry under `root` into `/workspace`. With an allowlist, entries whose
/// source resolves outside it are dropped; entries whose source cannot be resolved are kept
/// and counted.
pub fn transform<'a>(
    commands: Vec<Command<'a>>,
    root: &str,
    allowed: Option<Vec<String>>,
) -> Result<(Vec<Command<'a>>, usize), FilterError> {
    let win = windows(root);
    if !win && !root.starts_with('/') {
        return Err(FilterError::InvalidRoot);
    }
    let key = |name: &str| {
        if win {
            default_case_fold_str(name)
        } else {
            name.to_string()
        }
    };
    let allowed = allowed
        .map(|names| {
            let mut lookup = BTreeMap::new();
            for name in names {
                if lookup.get(&key(&name)).is_some_and(|old| old != &name) {
                    return Err(FilterError::AmbiguousAllowlist);
                }
                lookup.insert(key(&name), name);
            }
            Ok(lookup)
        })
        .transpose()?;
    let rewrite = Rewriter::new(root, win)?;
    let mut retained = Vec::new();
    let mut unresolved = 0;
    for mut command in commands {
        let original = source_relative(&command, root, win);
        let mut rel = original.clone();
        if let Some(lookup) = &allowed {
            if let Some(r) = &rel {
                let Some(canonical) = lookup.get(&key(r)) else {
                    continue;
                };
                rel = Some(canonical.clone());
            } else {
                unresolved += 1;
            }
        }
        // A directory inside the source's own path takes the canonical spelling too.
        let mut relative = None;
        if win
            && let (Some(old), Some(new), Some(directory)) = (
                &original,
                &rel,
                command
                    .string("directory")
                    .and_then(|s| workspace_path(&s, root, win)),
            )
        {
            let dir: Vec<&str> = directory
                .strip_prefix("/workspace/")
                .unwrap_or("")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            let old_parts: Vec<&str> = old.split('/').collect();
            let new_parts: Vec<&str> = new.split('/').collect();
            if dir.len() <= old_parts.len()
                && dir
                    .iter()
                    .zip(&old_parts)
                    .all(|(a, b)| default_case_fold_str(a) == default_case_fold_str(b))
            {
                let prefix = new_parts[..dir.len().min(new_parts.len())].join("/");
                command.set_string(
                    "directory",
                    &if prefix.is_empty() {
                        "/workspace".into()
                    } else {
                        format!("/workspace/{prefix}")
                    },
                );
                relative = Some((
                    old_parts[dir.len()..].join("/"),
                    new_parts[dir.len().min(new_parts.len())..].join("/"),
                ));
            }
        }
        let rename = original.as_deref().zip(rel.as_deref());
        let relative_rename = relative
            .as_ref()
            .map(|(old, new)| (old.as_str(), new.as_str()));
        let respell =
            |value: String| canonicalize(canonicalize(value, rename, win), relative_rename, win);
        for key in ["directory", "file"] {
            if key == "file"
                && let Some(r) = &rel
            {
                command.set_string(key, &format!("/workspace/{r}"));
                continue;
            }
            if let Some(value) = command.string(key) {
                let value = workspace_path(&value, root, win)
                    .unwrap_or_else(|| rewrite.rewrite(&value, true));
                command.set_string(key, &value);
            }
        }
        if let Some(value) = command.string("command") {
            let value = respell(rewrite.rewrite(&value, false));
            command.set_string(
                "command",
                &if win { normalize_command(value) } else { value },
            );
        }
        let arguments = command
            .fields
            .get("arguments")
            .and_then(|raw| serde_json::from_str::<Vec<&RawValue>>(raw.get()).ok());
        if let Some(arguments) = arguments {
            // Rewrite string arguments; keep anything else as it was.
            let arguments: Vec<Box<RawValue>> = arguments
                .into_iter()
                .map(|raw| match serde_json::from_str::<String>(raw.get()) {
                    Ok(value) => {
                        let value = respell(rewrite.rewrite(&value, true));
                        let value = if win {
                            normalize_argument(value)
                        } else {
                            value
                        };
                        to_raw_value(&value).expect("a string serializes")
                    }
                    Err(_) => raw.to_owned(),
                })
                .collect();
            command.set(
                "arguments",
                to_raw_value(&arguments).expect("raw JSON serializes"),
            );
        }
        retained.push(command);
    }
    Ok((retained, unresolved))
}
