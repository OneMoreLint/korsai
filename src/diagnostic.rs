pub use crate::rules::Lint;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub file: String,
    pub line: u32,
    /// 1-based character column.
    pub column: u32,
    /// Where the code the finding is about ends: its last line and the column after it.
    /// `None` for findings about a name, which the output measures from the source.
    pub end: Option<(u32, u32)>,
}

impl Location {
    /// A finding about the name at `line` and `column`; the output measures where it ends.
    #[must_use]
    pub fn at(file: String, line: u32, column: u32) -> Location {
        Location {
            file,
            line,
            column,
            end: None,
        }
    }

    /// The start of `file`, for findings about a whole file.
    #[must_use]
    pub fn file_start(file: String) -> Location {
        Location::at(file, 1, 1)
    }
}

/// A remark that is not a finding, such as an unused suppression. It never fails the run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Note {
    pub location: Location,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub lint: Lint,
    pub key: String,
    pub message: String,
    pub location: Option<Location>,
    /// The facts behind the finding.
    pub evidence: Vec<String>,
    /// The change this finding asks for, naming the code involved.
    pub fix: String,
    /// When the code is fine as it is, and how to say so.
    pub legit_if: String,
    /// The changes to the source that `korsai fix` makes for the finding; empty when the fix
    /// needs a person.
    pub edits: Vec<Edit>,
}

/// A change to one file that `korsai fix` makes. Points are 1-based lines and columns
/// counted in characters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edit {
    pub file: String,
    pub start: (u32, u32),
    /// The point after the code the edit takes.
    pub end: (u32, u32),
    pub change: Change,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// The code, which reads `from`, becomes `to`.
    Replace { from: String, to: String },
    /// A definition goes, with its doc comment, attributes and the line breaks after it.
    Delete,
    /// The identifier `from`, the first one from `start` to the end of its line, becomes
    /// `to`: a call or path whose span starts before the name.
    Rename { from: String, to: String },
    /// The name from `start` to `end` leaves its `pub use`: the statement goes, or the name
    /// leaves its `{ .. }` group. A lone path that the module itself names stays as a private
    /// `use`.
    DeleteUse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}
