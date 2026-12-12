use ra_ap_hir::{AsAssocItem, AssocItemContainer, Function};
use ra_ap_ide_db::RootDatabase;
use ra_ap_syntax::ast::{self, AstNode, HasArgList, HasAttrs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clock {
    Real,
    Fake,
}

const TABLE: &[(&str, Clock)] = &[
    ("std::thread::sleep", Clock::Real),
    ("std::thread::sleep_ms", Clock::Real),
    ("std::thread::park_timeout", Clock::Real),
    ("std::time::Instant::now", Clock::Real),
    ("std::time::SystemTime::now", Clock::Real),
    ("tokio::time::sleep", Clock::Real),
    ("tokio::time::sleep_until", Clock::Real),
    ("tokio::time::interval", Clock::Real),
    ("tokio::time::interval_at", Clock::Real),
    ("tokio::time::Instant::now", Clock::Real),
    ("async_std::task::sleep", Clock::Real),
    ("chrono::Utc::now", Clock::Real),
    ("chrono::Local::now", Clock::Real),
    ("tokio::time::pause", Clock::Fake),
    ("tokio::time::advance", Clock::Fake),
];

pub fn keeping_time(db: &RootDatabase, function: Function) -> Option<(&'static str, Clock)> {
    let module = function.module(db);
    let krate = module.krate(db).display_name(db)?.crate_name().as_str().to_owned();
    let mut path: Vec<String> = module
        .path_to_root(db)
        .iter()
        .filter_map(|module| module.name(db))
        .map(|name| name.as_str().to_owned())
        .collect();
    path.reverse();
    let owner = function
        .as_assoc_item(db)
        .and_then(|assoc| match assoc.container(db) {
            AssocItemContainer::Impl(imp) => imp.self_ty(db).as_adt().map(|adt| adt.name(db)),
            AssocItemContainer::Trait(_) => None,
        })
        .map(|name| name.as_str().to_owned());
    let name = function.name(db).as_str().to_owned();
    TABLE.iter().copied().find(|(call, _)| {
        let segments: Vec<&str> = call.split("::").collect();
        let [first, middle @ .., last] = segments.as_slice() else {
            return false;
        };
        let (modules, ty) = match middle {
            [modules @ .., ty] if ty.starts_with(char::is_uppercase) => (modules, Some(*ty)),
            _ => (middle, None),
        };
        *first == krate
            && *last == name
            && owner.as_deref() == ty
            && is_subsequence(modules, &path)
    })
}

fn is_subsequence(wanted: &[&str], path: &[String]) -> bool {
    let mut path = path.iter();
    wanted.iter().all(|segment| path.any(|part| part == segment))
}

pub fn waits_zero(name: &ast::NameRef) -> bool {
    let Some(call) = super::access::callee_of(name) else {
        return false;
    };
    let last = if let Some(call) = ast::CallExpr::cast(call.clone()) {
        call.arg_list().and_then(|list| list.args().last())
    } else {
        ast::MethodCallExpr::cast(call).and_then(|call| call.arg_list()?.args().last())
    };
    last.is_some_and(|argument| written_zero(&argument))
}

fn written_zero(expression: &ast::Expr) -> bool {
    match expression {
        ast::Expr::Literal(literal) => {
            let text = literal.syntax().text().to_string();
            let digits = text
                .split(|c: char| c.is_ascii_alphabetic())
                .next()
                .unwrap_or_default()
                .replace('_', "");
            digits.contains('0') && digits.chars().all(|c| c == '0' || c == '.')
        }
        ast::Expr::PathExpr(path) => path
            .path()
            .and_then(|path| path.segment())
            .and_then(|segment| segment.name_ref())
            .is_some_and(|name| matches!(name.text(), "ZERO" | "zero")),
        ast::Expr::FieldExpr(field) => field
            .name_ref()
            .is_some_and(|name| matches!(name.text(), "ZERO" | "zero")),
        ast::Expr::CallExpr(call) => {
            let arguments: Vec<ast::Expr> = call.arg_list().into_iter().flat_map(|list| list.args()).collect();
            matches!(arguments.as_slice(), [only] if written_zero(only))
        }
        ast::Expr::ParenExpr(group) => group.expr().is_some_and(|inner| written_zero(&inner)),
        _ => false,
    }
}

pub fn starts_paused(function: &ast::Fn) -> bool {
    function.attrs().any(|attr| {
        let Some(meta) = attr.meta() else {
            return false;
        };
        let is_test = meta
            .path()
            .and_then(|path| path.segment())
            .and_then(|segment| segment.name_ref())
            .is_some_and(|name| name.text() == "test");
        let ast::Meta::TokenTreeMeta(meta) = meta else {
            return false;
        };
        let text: String = meta
            .token_tree()
            .map_or_default(|tree| tree.syntax().text().to_string())
            .split_whitespace()
            .collect();
        is_test && text.contains("start_paused=true")
    })
}
