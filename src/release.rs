//! Release metadata for the image workflow: version tags and the per-family build matrix.
use serde::Serialize;
use std::{fmt, fs, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Tag,
    Images,
    Empty,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Tag => "invalid stable release version",
            Self::Images => "cannot read the images directory",
            Self::Empty => "no release Dockerfiles found",
        })
    }
}
impl std::error::Error for Error {}

#[derive(Debug, Serialize)]
struct Image {
    family: String,
    platforms: &'static str,
}
#[derive(Debug, Serialize)]
struct Matrix {
    include: Vec<Image>,
}
#[derive(Debug, Serialize)]
pub struct Metadata {
    patch: String,
    minor: String,
    major: String,
    matrix: Matrix,
    tags: String,
}

/// Metadata for a stable `vX.Y.Z` tag and every `images/<family>/Dockerfile`.
pub fn prepare(tag: &str, images: &Path) -> Result<Metadata, Error> {
    let version =
        semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).map_err(|_| Error::Tag)?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err(Error::Tag);
    }
    let mut include = Vec::new();
    for entry in fs::read_dir(images).map_err(|_| Error::Images)? {
        let entry = entry.map_err(|_| Error::Images)?;
        if !entry.path().join("Dockerfile").is_file() {
            continue;
        }
        let family = entry.file_name().into_string().map_err(|_| Error::Images)?;
        // Upstream indexers for these two ship x86_64 binaries only.
        let platforms = if matches!(family.as_str(), "clang" | "ruby") {
            "linux/amd64"
        } else {
            "linux/amd64,linux/arm64"
        };
        include.push(Image { family, platforms });
    }
    if include.is_empty() {
        return Err(Error::Empty);
    }
    include.sort_by(|a, b| a.family.cmp(&b.family));
    let patch = version.to_string();
    let minor = format!("{}.{}", version.major, version.minor);
    let major = version.major.to_string();
    let tags = [patch.as_str(), &minor, &major, "v1", "latest"]
        .map(|tag| format!("type=raw,value={tag}"))
        .join("\n");
    Ok(Metadata {
        patch,
        minor,
        major,
        matrix: Matrix { include },
        tags,
    })
}

impl Metadata {
    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("metadata serializes")
    }
    /// `GITHUB_OUTPUT` lines: `matrix` as JSON and `tags` as a multiline value.
    pub fn github_output(&self) -> String {
        format!(
            "matrix={}\ntags<<GRAPHIT_SCIP_RELEASE_TAGS\n{}\nGRAPHIT_SCIP_RELEASE_TAGS\n",
            serde_json::to_string(&self.matrix).expect("matrix serializes"),
            self.tags
        )
    }
}
