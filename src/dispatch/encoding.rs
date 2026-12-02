//! Fill `Document.position_encoding` when a producer leaves it unspecified.
//! Coordinates are never converted. See docs/indexing.md.
use super::{Control, Error, Family};
use protobuf::{CodedInputStream, CodedOutputStream, Message, rt::WireType};
use scip::types::{Document, Metadata, PositionEncoding, SymbolInformation};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

/// The units each pinned producer uses when it does not say.
fn producer_encoding(family: Family) -> Option<PositionEncoding> {
    use PositionEncoding::{
        UTF8CodeUnitOffsetFromLineStart as Utf8, UTF16CodeUnitOffsetFromLineStart as Utf16,
    };
    match family {
        Family::Go | Family::Clang | Family::Php | Family::Ruby => Some(Utf8),
        Family::TypeScript | Family::Python | Family::Java | Family::Dotnet | Family::Dart => {
            Some(Utf16)
        }
        // rust-analyzer states its encoding; its image revision floats, so nothing is assumed.
        Family::Rust => None,
    }
}

/// Rewrite the index at `path` in place. The original stays untouched unless the rewrite succeeds.
pub(super) fn normalize(path: &Path, family: Family, control: &Control) -> Result<(), Error> {
    // The protobuf streams buffer their own I/O.
    let mut input = File::open(path).map_err(|_| Error::Io)?;
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().ok_or(Error::Config)?)
        .map_err(|_| Error::Io)?;
    rewrite(&mut input, temporary.as_file_mut(), family, control)?;
    // Readable by the caller even when the container's user is not the caller's (a sandbox
    // runs the indexer as an unprivileged user); the output directory is the caller's own.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))
            .map_err(|_| Error::Io)?;
    }
    temporary.persist(path).map_err(|_| Error::Io)?;
    Ok(())
}

fn write_message<M: Message>(
    output: &mut CodedOutputStream<'_>,
    field: u32,
    value: &M,
) -> protobuf::Result<()> {
    output.write_tag(field, WireType::LengthDelimited)?;
    value.write_length_delimited_to(output)
}

/// Stream the index one top-level message at a time, so the corpus is never held in memory.
/// Unknown top-level fields are dropped.
fn rewrite(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    family: Family,
    control: &Control,
) -> Result<(), Error> {
    let mut input = CodedInputStream::new(reader);
    let mut output = CodedOutputStream::new(writer);
    let mut metadata_seen = false;
    while let Some(tag) = input.read_raw_tag_or_eof().map_err(|_| Error::Input)? {
        control.check()?;
        match tag {
            10 => {
                let metadata: Metadata = input.read_message().map_err(|_| Error::Input)?;
                metadata_seen = true;
                write_message(&mut output, 1, &metadata).map_err(|_| Error::Io)?;
            }
            18 => {
                let mut document: Document = input.read_message().map_err(|_| Error::Input)?;
                if document.position_encoding.value() == 0 {
                    document.position_encoding =
                        producer_encoding(family).ok_or(Error::Input)?.into();
                }
                write_message(&mut output, 2, &document).map_err(|_| Error::Io)?;
            }
            26 => {
                let symbol: SymbolInformation = input.read_message().map_err(|_| Error::Input)?;
                write_message(&mut output, 3, &symbol).map_err(|_| Error::Io)?;
            }
            _ => protobuf::rt::skip_field_for_tag(tag, &mut input).map_err(|_| Error::Input)?,
        }
    }
    if !metadata_seen {
        return Err(Error::Input);
    }
    output.flush().map_err(|_| Error::Io)
}

#[cfg(test)]
mod tests;
