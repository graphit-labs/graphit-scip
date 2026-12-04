//! Translate a host compilation database into the indexer's workspace (`/workspace` in the
//! container).
use regex::{Regex, RegexBuilder};
use serde_json::value::{RawValue, to_raw_value};
use std::{borrow::Cow, collections::BTreeMap, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterError {
    InvalidJson,
    InvalidRoot,
    InvalidWorkspace,
}
impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidJson => "compilation database must be a JSON array of objects",
            Self::InvalidRoot => "host root must be an absolute path",
            Self::InvalidWorkspace => "workspace must be an absolute POSIX path",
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
/// Whether `value` is `workspace` or below it.
fn within(value: &str, workspace: &str) -> bool {
    value
        .strip_prefix(workspace)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
/// `value` as an absolute workspace path, if it lies under the host root.
fn workspace_path(value: &str, root: &str, win: bool, workspace: &str) -> Option<String> {
    let value_slash = if win {
        value.replace('\\', "/")
    } else {
        value.to_string()
    };
    if within(&value_slash, workspace) {
        let result = normalize(&value_slash);
        return within(&result, workspace).then_some(result);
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
        return Some(workspace.into());
    }
    // Compare path components, not byte offsets: lowercasing can expand Unicode characters.
    let roots: Vec<&str> = root.split('/').collect();
    let candidates: Vec<&str> = candidate.split('/').collect();
    if roots.len() >= candidates.len() || !roots.iter().zip(&candidates).all(|(a, b)| same(a, b)) {
        return None;
    }
    Some(format!(
        "{workspace}/{}",
        candidates[roots.len()..].join("/")
    ))
}
/// The entry's source file relative to the workspace.
fn source_relative(
    command: &Command<'_>,
    root: &str,
    win: bool,
    workspace: &str,
) -> Option<String> {
    let source = command.string("file")?;
    let mapped = workspace_path(&source, root, win, workspace).or_else(|| {
        if source.starts_with('/') || windows(&source) {
            return None;
        }
        let base = workspace_path(&command.string("directory")?, root, win, workspace)?;
        Some(normalize(&format!("{base}/{}", source.replace('\\', "/"))))
    })?;
    mapped
        .strip_prefix(workspace)?
        .strip_prefix('/')
        .map(str::to_string)
}

/// Replaces host-root path prefixes inside free-form argument text.
struct Rewriter {
    prefixes: Vec<Regex>,
    joined_flag: Regex,
    win: bool,
    workspace: String,
}
impl Rewriter {
    fn new(root: &str, win: bool, workspace: &str) -> Result<Self, FilterError> {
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
            workspace: workspace.into(),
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
                out.push_str(&self.workspace);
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
/// Windows: the entry's relative source, as written in `file`, with forward slashes
/// wherever it stands as a whole word in the command line.
fn slash_source(value: String, file: &str) -> String {
    if !file.contains('\\') || windows(file) {
        return value;
    }
    let boundary = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\''));
    let mut output = String::new();
    let mut cursor = 0;
    for (start, _) in value.match_indices(file) {
        let end = start + file.len();
        if boundary(value[..start].chars().next_back()) && boundary(value[end..].chars().next()) {
            output.push_str(&value[cursor..start]);
            output.push_str(&file.replace('\\', "/"));
            cursor = end;
        }
    }
    output.push_str(&value[cursor..]);
    output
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

/// Translate every entry's paths under `root` into `workspace` (an absolute POSIX path,
/// `/workspace` in the container); other paths are kept.
pub fn transform<'a>(
    mut commands: Vec<Command<'a>>,
    root: &str,
    workspace: &str,
) -> Result<Vec<Command<'a>>, FilterError> {
    let win = windows(root);
    if !win && !root.starts_with('/') {
        return Err(FilterError::InvalidRoot);
    }
    let workspace = workspace.trim_end_matches('/');
    if !workspace.starts_with('/') {
        return Err(FilterError::InvalidWorkspace);
    }
    let rewrite = Rewriter::new(root, win, workspace)?;
    for command in &mut commands {
        let source = source_relative(command, root, win, workspace);
        let file = command.string("file");
        for key in ["directory", "file"] {
            if key == "file"
                && let Some(source) = &source
            {
                command.set_string(key, &format!("{workspace}/{source}"));
                continue;
            }
            if let Some(value) = command.string(key) {
                let value = workspace_path(&value, root, win, workspace)
                    .unwrap_or_else(|| rewrite.rewrite(&value, true));
                command.set_string(key, &value);
            }
        }
        if let Some(value) = command.string("command") {
            let mut value = rewrite.rewrite(&value, false);
            if win {
                value = normalize_command(value);
                if let Some(file) = &file {
                    value = slash_source(value, file);
                }
            }
            command.set_string("command", &value);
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
                        let value = rewrite.rewrite(&value, true);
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
    }
    Ok(commands)
}
