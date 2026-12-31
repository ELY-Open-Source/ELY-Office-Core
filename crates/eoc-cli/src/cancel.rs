use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use signal_hook::consts::{SIGINT, SIGTERM};

use crate::error::{Failure, Result};

/// Set by Ctrl+C, Ctrl+Break or a termination request and observed until outputs are published.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn listen() -> io::Result<Self> {
        let cancel = Self::default();
        #[cfg(windows)]
        const SIGBREAK: i32 = 21;
        #[cfg(windows)]
        signal_hook::flag::register(SIGBREAK, cancel.0.clone())?;
        for signal in [SIGINT, SIGTERM] {
            signal_hook::flag::register(signal, cancel.0.clone())?;
        }
        Ok(cancel)
    }

    pub fn flag(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }

    pub fn requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn check(&self) -> Result<()> {
        if self.requested() {
            return Err(Failure::cancelled());
        }
        Ok(())
    }
}
