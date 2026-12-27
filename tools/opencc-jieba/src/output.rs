use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

struct TempOutput {
    path: std::path::PathBuf,
    committed: bool,
}

impl Drop for TempOutput {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl TempOutput {
    fn create(destination: &Path) -> io::Result<(Self, File)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                destination.with_file_name(format!(".opencc-{}-{id}.tmp", std::process::id()));
            if path == destination {
                continue;
            }
            match File::options().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok((
                        Self {
                            path,
                            committed: false,
                        },
                        file,
                    ))
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn commit(mut self, destination: &Path) -> io::Result<()> {
        std::fs::rename(&self.path, destination)?;
        self.committed = true;
        Ok(())
    }
}

/// Regular files use sibling rename (Unix rename or Windows MoveFileEx with
/// replacement, which can fail for read-only or delete-locked targets).
/// This replaces the directory entry and its metadata, not other hard links.
/// Flush and close precede publication. No file or directory sync is done
/// for power-loss durability. Devices and stdout stream directly.
pub(super) fn write_output<T>(
    path: Option<&Path>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<T>,
) -> io::Result<T> {
    let mut temp = None;
    let mut writer: Box<dyn Write> = match path {
        None => Box::new(BufWriter::new(io::stdout().lock())),
        Some(path) => {
            super::validate_output_path(path)?;
            let resolved;
            let destination = if path.is_symlink() {
                resolved = path.canonicalize()?;
                resolved.as_path()
            } else {
                path
            };
            let regular = match std::fs::metadata(destination) {
                Ok(meta) if meta.is_file() && meta.permissions().readonly() => {
                    return Err(io::ErrorKind::PermissionDenied.into())
                }
                Ok(meta) => meta.is_file(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Err(error) => return Err(error),
            };
            let file = if regular {
                let (guard, file) = TempOutput::create(destination)?;
                temp = Some((guard, destination.to_owned()));
                file
            } else {
                File::options().write(true).open(destination)?
            };
            Box::new(BufWriter::new(file))
        }
    };
    let result = write(&mut writer)?;
    writer.flush()?;
    drop(writer);
    if let Some((guard, destination)) = temp {
        guard.commit(&destination)?;
    }
    Ok(result)
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use std::fs;

    #[test]
    fn transactional_text_output() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("opencc-output-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("out");
        write_output(Some(&path), |out| out.write_all(b"old"))?;
        write_output(Some(&path), |out| out.write_all(b"A"))?;
        let alias = dir.join("alias");
        fs::hard_link(&path, &alias)?;
        assert!(super::super::validate_distinct_input_output(&path, &alias).is_err());
        fs::remove_file(&alias)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path, &alias)?;
            assert!(super::super::validate_distinct_input_output(&path, &alias).is_err());
            fs::remove_file(&alias)?;
        }

        assert!(write_output(Some(&path), |out| {
            out.write_all(b"partial")?;
            out.flush()?;
            Err::<(), _>(io::Error::other("injected write failure"))
        })
        .is_err());
        assert_eq!(fs::read(&path)?, b"A");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = File::options().read(true).share_mode(1).open(&path)?;
            assert!(write_output(Some(&path), |out| out.write_all(b"locked")).is_err());
            drop(lock);
            let mut permissions = fs::metadata(&path)?.permissions();
            let original = permissions.clone();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions)?;
            let result = write_output(Some(&path), |out| out.write_all(b"read only"));
            fs::set_permissions(&path, original)?;
            assert!(result.is_err());
            assert_eq!(fs::read(&path)?, b"A");
        }

        let (guard, file) = TempOutput::create(&path)?;
        drop(file);
        assert!(guard.commit(&dir).is_err());
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        fs::remove_file(path)?;
        fs::remove_dir(dir)
    }

    #[cfg(unix)]
    #[test]
    fn device_flush_failure() {
        let full = Path::new("/dev/full");
        if full.exists() {
            assert!(write_output(Some(full), |out| out.write_all(b"pending")).is_err());
        }
    }
}
