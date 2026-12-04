//! Preparing the workspace without privileges: a copy of the read-only source into a
//! writable directory, so a run needs no overlay mount, no `SYS_ADMIN` and no root.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Copies the tree at `source` into the existing, empty directory `target`: directories
/// (writable by the caller, so the copy can always be removed), regular files with their
/// permission bits, and symbolic links as links (never followed; skipped on Windows). The top-level `.git` is left out: a checkout's object store may live
/// outside it. Device files, sockets and FIFOs are skipped, and so is every directory in
/// `skip` that lies inside the source (the run's own workspace, caches or output).
/// Returns the number of regular files copied.
pub fn copy_tree(source: &Path, target: &Path, skip: &[&Path]) -> io::Result<u64> {
    if fs::read_dir(target)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the workspace must be an empty directory",
        ));
    }
    let source = fs::canonicalize(source)?;
    let skip: Vec<PathBuf> = skip
        .iter()
        .chain([&target])
        .filter_map(|path| fs::canonicalize(path).ok())
        .collect();
    let mut copied = 0;
    let mut stack = vec![(source, target.to_owned(), true)];
    while let Some((from, to, top)) = stack.pop() {
        for entry in fs::read_dir(&from)? {
            let entry = entry?;
            if top && entry.file_name() == ".git" || skip.contains(&entry.path()) {
                continue;
            }
            let kind = entry.file_type()?;
            let destination = to.join(entry.file_name());
            if kind.is_symlink() {
                #[cfg(unix)]
                std::os::unix::fs::symlink(fs::read_link(entry.path())?, &destination)?;
            } else if kind.is_dir() {
                fs::create_dir(&destination)?;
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
    fn copies_files_modes_and_links_but_not_git_or_skipped_directories() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let target = source.join("state/workspace");
        fs::create_dir_all(source.join(".git/objects")).unwrap();
        fs::create_dir_all(source.join("pkg/inner/.git")).unwrap();
        fs::create_dir_all(source.join("state/cache")).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(source.join(".git/HEAD"), "x").unwrap();
        fs::write(source.join("go.mod"), "module x\n").unwrap();
        fs::write(source.join("pkg/inner/.git/HEAD"), "kept below the top").unwrap();
        fs::write(source.join("pkg/run.sh"), "#!/bin/sh\n").unwrap();
        fs::write(source.join("state/cache/blob"), "cache").unwrap();
        fs::write(source.join("state/kept"), "kept").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(source.join("pkg/run.sh"), fs::Permissions::from_mode(0o755))
                .unwrap();
            std::os::unix::fs::symlink("/etc/passwd", source.join("link")).unwrap();
        }
        let cache = source.join("state/cache");
        assert_eq!(copy_tree(&source, &target, &[&cache]).unwrap(), 4);
        assert!(!target.join(".git").exists());
        assert!(!target.join("state/cache").exists());
        assert!(!target.join("state/workspace").exists());
        assert_eq!(
            fs::read_to_string(target.join("state/kept")).unwrap(),
            "kept"
        );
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
        assert_eq!(
            copy_tree(&source, &target, &[]).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }
}
