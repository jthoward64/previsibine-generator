// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a run failed, for a host to act on, carried by its [`io::Error`].

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Other,
    /// The host ended it.
    Stopped,
    /// What the host gave is wrong.
    Input,
    NoGpu,
    /// The GPU stopped working for this process; another run can work.
    GpuLost,
    /// A file or note was refused.
    NotTaken,
    /// An error in this library.
    Internal,
}

#[derive(Debug)]
struct Coded(Failure, String);

impl std::fmt::Display for Coded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for Coded {}

impl Failure {
    pub fn error(self, why: impl Into<String>) -> io::Error {
        let kind = match self {
            Self::Stopped => io::ErrorKind::Interrupted,
            Self::Input => io::ErrorKind::InvalidInput,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, Coded(self, why.into()))
    }

    pub fn of(error: &io::Error) -> Self {
        error.get_ref().and_then(|e| e.downcast_ref::<Coded>()).map_or(Self::Other, |c| c.0)
    }
}
