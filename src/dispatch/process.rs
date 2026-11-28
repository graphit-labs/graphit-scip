use super::{Control, Error};
use process_wrap::std::{ChildWrapper, CommandWrap};
use std::{
    io::{ErrorKind, Read},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::Duration,
};

const POLL: Duration = Duration::from_millis(10);

/// The child's whole process group (Unix) or job (Windows), killed and reaped on drop.
struct Group(Box<dyn ChildWrapper>);
impl Drop for Group {
    fn drop(&mut self) {
        // Fails harmlessly when the group is already empty.
        let _ = self.0.start_kill();
        let _ = self.0.wait();
    }
}

fn exit(status: ExitStatus) -> Result<(), Error> {
    if status.success() {
        return Ok(());
    }
    #[cfg(unix)]
    let code = {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1))
    };
    #[cfg(not(unix))]
    let code = status.code().unwrap_or(1);
    Err(Error::Child(code))
}

/// Run `command` in its own process group until it exits, the deadline passes or
/// the dispatch is cancelled. Any remaining descendants are killed either way.
/// With `capture`, returns the child's stdout.
pub(super) fn execute(
    mut command: Command,
    control: &Control,
    capture: bool,
) -> Result<Vec<u8>, Error> {
    control.check()?;
    if capture {
        command.stdout(Stdio::piped());
    }
    let mut wrapper = CommandWrap::from(command);
    #[cfg(unix)]
    wrapper.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    wrapper.wrap(process_wrap::std::JobObject);
    let mut group = Group(wrapper.spawn().map_err(|error| match error.kind() {
        ErrorKind::NotFound => Error::MissingTool,
        ErrorKind::PermissionDenied => Error::DeniedTool,
        _ => {
            eprintln!("SCIP process spawn failed: {error}");
            Error::Io
        }
    })?);
    let reader = group.0.stdout().take().map(|mut stdout| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).map(|_| bytes)
        })
    });
    let result = loop {
        if let Err(error) = control.check() {
            break Err(error);
        }
        // Poll the direct child only: the group wrapper's own polling would reap
        // the leader early (Unix) or consume job notifications (Windows).
        match group.0.inner_mut().try_wait() {
            Ok(Some(status)) => break exit(status),
            Ok(None) => thread::sleep(POLL),
            Err(error) => {
                eprintln!("SCIP process wait failed: {error}");
                break Err(Error::Io);
            }
        }
    };
    // A descendant can still hold stdout open after the leader exits.
    drop(group);
    let bytes = match reader {
        Some(reader) => reader
            .join()
            .map_err(|_| Error::Io)?
            .map_err(|_| Error::Io)?,
        None => Vec::new(),
    };
    result.map(|()| bytes)
}
