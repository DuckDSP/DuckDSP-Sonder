use std::fmt;
use std::path::PathBuf;

use mastering_protocol::ChangeError;

/// Everything a session operation can refuse or fail on. The messages
/// are written for the agent: they say what to do next.
#[derive(Debug)]
pub enum AgentError {
    Io {
        path: PathBuf,
        error: std::io::Error,
    },
    /// The source or a render could not be read or written as WAV.
    Audio {
        path: PathBuf,
        error: String,
    },
    /// A session file that does not parse.
    Corrupt {
        path: PathBuf,
        error: String,
    },
    UnsupportedRate(f64),
    /// The source changed since the session was opened.
    SourceChanged(PathBuf),
    /// Refused parameter changes; nothing was applied.
    Changes(Vec<ChangeError>),
    UnknownSnapshot(u32),
    UnknownRender(u32),
    UnknownProposal(u32),
    /// A request that does not make sense (empty rationale, segment
    /// outside the file, …).
    Invalid(String),
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Audio { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Corrupt { path, error } => {
                write!(f, "{}: unreadable session file: {error}", path.display())
            }
            Self::UnsupportedRate(sr) => write!(
                f,
                "{sr} Hz is not supported (44.1, 48, 88.2, 96, 176.4 or 192 kHz)"
            ),
            Self::SourceChanged(p) => write!(
                f,
                "{} changed since the session was opened: open a new session on it",
                p.display()
            ),
            Self::Changes(errors) => {
                write!(f, "nothing applied: ")?;
                for (i, e) in errors.iter().enumerate() {
                    if i > 0 {
                        write!(f, "; ")?;
                    }
                    write!(f, "{e}")?;
                }
                Ok(())
            }
            Self::UnknownSnapshot(id) => write!(f, "no snapshot {id} in this session"),
            Self::UnknownRender(id) => write!(f, "no render {id} in this session"),
            Self::UnknownProposal(id) => write!(f, "no proposal {id} in this session"),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for AgentError {}

pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> AgentError {
    let path = path.into();
    move |error| AgentError::Io { path, error }
}
