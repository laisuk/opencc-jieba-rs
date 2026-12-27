use std::{error, fmt, io};

/// I/O and format errors from [`crate::Jieba`] dictionary loading and [`crate::HmmModel::load`].
#[derive(Debug)]
pub enum Error {
    /// I/O errors
    Io(io::Error),
    /// Dictionary frequency failed to parse as `usize`.
    InvalidDictEntry(String),
    /// HMM model format error, with a diagnostic describing the invalid data.
    InvalidHmmModel(String),
}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(err) => err.fmt(f),
            Error::InvalidDictEntry(err) => write!(f, "invalid dictionary entry: {err}"),
            Error::InvalidHmmModel(err) => write!(f, "invalid HMM model: {err}"),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Error::Io(err) => Some(err),
            Error::InvalidDictEntry(_) | Error::InvalidHmmModel(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn display_and_source_preserve_error_details() {
        let io = Error::from(io::Error::other("read failed"));
        assert_eq!(io.to_string(), "read failed");
        assert_eq!(io.source().unwrap().to_string(), "read failed");
        let dict = Error::InvalidDictEntry("bad frequency".into());
        assert_eq!(dict.to_string(), "invalid dictionary entry: bad frequency");
        assert!(dict.source().is_none());
        let hmm = Error::InvalidHmmModel("bad state".into());
        assert_eq!(hmm.to_string(), "invalid HMM model: bad state");
        assert!(hmm.source().is_none());
    }
}
