//! Preparing `/workspace` without privileges: a copy of the read-only `/source` into a
//! writable directory the caller provides (a size-limited tmpfs), so the image needs no
//! overlay mount, no `SYS_ADMIN` and no root.
use std::{fs, io, path::Path};

/// Copies the tree at `source` into the existing directory `target`: directories, regular
/// files with their permission bits, and symbolic links as links (never followed). The
/// top-level `.git` is left out: a checkout's object store may live outside it. Device
/// files, sockets and FIFOs are skipped.
pub fn copy_tree(source: &Path, target: &Path) -> io::Result<u64> {
    let mut copied = 0;
    let mut stack = vec![(source.to_owned(), target.to_owned(), true)];
    while let Some((from, to, top)) = stack.pop() {
        for entry in fs::read_dir(&from)? {
            let entry = entry?;
            if top && entry.file_name() == ".git" {
                continue;
            }
            let kind = entry.file_type()?;
            let destination = to.join(entry.file_name());
            if kind.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(fs::read_link(entry.path())?, &destination)?;
            } else if kind.is_dir() {
                fs::create_dir(&destination)?;
                fs::set_permissions(&destination, entry.metadata()?.permissions())?;
                stack.push((entry.path(), destination, false));
            } else if kind.is_file() {
                fs::copy(entry.path(), &destination)?;
                copied += 1;
            }
        }
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_files_modes_and_links_but_not_git() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = dir.path().join("target");
        fs::create_dir_all(source.join(".git/objects")).unwrap();
        fs::create_dir_all(source.join("pkg/inner/.git")).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join(".git/HEAD"), "x").unwrap();
        fs::write(source.join("go.mod"), "module x\n").unwrap();
        fs::write(source.join("pkg/inner/.git/HEAD"), "kept below the top").unwrap();
        fs::write(source.join("pkg/run.sh"), "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(source.join("pkg/run.sh"), fs::Permissions::from_mode(0o755))
                .unwrap();
            std::os::unix::fs::symlink("/etc/passwd", source.join("link")).unwrap();
        }
        assert_eq!(copy_tree(&source, &target).unwrap(), 3);
        assert!(!target.join(".git").exists());
        assert_eq!(
            fs::read_to_string(target.join("go.mod")).unwrap(),
            "module x\n"
        );
        assert!(target.join("pkg/inner/.git/HEAD").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(target.join("pkg/run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
            assert_eq!(
                fs::read_link(target.join("link")).unwrap(),
                Path::new("/etc/passwd")
            );
        }
    }
}
