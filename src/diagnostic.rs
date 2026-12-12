#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lint {
    ModuleCycle,
    Tangle,
    FieldLeak,
    ShallowModule,
    WideDirectory,
    LongFile,
    TimeInTest,
    SilentError,
    BlockingInAsync,
    StringlyError,
    SingleImplTrait,
    UnwiredCode,
}

impl Lint {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Lint::ModuleCycle => "module-cycle",
            Lint::Tangle => "tangle",
            Lint::FieldLeak => "field-leak",
            Lint::ShallowModule => "shallow-module",
            Lint::WideDirectory => "wide-directory",
            Lint::LongFile => "long-file",
            Lint::TimeInTest => "time-in-test",
            Lint::SilentError => "silent-error",
            Lint::BlockingInAsync => "blocking-in-async",
            Lint::StringlyError => "stringly-error",
            Lint::SingleImplTrait => "single-impl-trait",
            Lint::UnwiredCode => "unwired-code",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Lint> {
        [
            Lint::ModuleCycle,
            Lint::Tangle,
            Lint::FieldLeak,
            Lint::ShallowModule,
            Lint::WideDirectory,
            Lint::LongFile,
            Lint::TimeInTest,
            Lint::SilentError,
            Lint::BlockingInAsync,
            Lint::StringlyError,
            Lint::SingleImplTrait,
            Lint::UnwiredCode,
        ]
        .into_iter()
        .find(|lint| lint.name() == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub lint: Lint,
    pub key: String,
    pub message: String,
    pub location: Option<Location>,
    pub notes: Vec<String>,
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
