//! Container dispatcher: index /workspace into /output/index.scip for `GRAPHIT_SCIP_FAMILY`.
use graphit_scip_tools::dispatch::{self, Control, Error, Settings};
use std::{sync::atomic::Ordering, time::Duration};

fn execute() -> Result<(), Error> {
    let timeout = match std::env::var("GRAPHIT_SCIP_TIMEOUT_MS") {
        Ok(value) => Some(Duration::from_millis(
            value
                .parse()
                .ok()
                .filter(|&ms| ms > 0)
                .ok_or(Error::Config)?,
        )),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err(Error::Config),
    };
    let control = Control::with_timeout(timeout);
    let cancelled = control.cancelled.clone();
    ctrlc::set_handler(move || cancelled.store(true, Ordering::Relaxed)).map_err(|_| Error::Io)?;
    dispatch::run(&Settings::container()?, &control)
}

fn main() {
    if let Err(error) = execute() {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}
