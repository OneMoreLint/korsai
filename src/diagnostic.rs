#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lint {
    ModuleCycle,
    Tangle,
    FieldLeak,
    ShallowModule,
    WideDirectory,
    LongFile,
    TimeInTest,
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
