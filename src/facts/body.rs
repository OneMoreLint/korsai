use std::collections::BTreeMap;

use ra_ap_hir::{PathResolution, Semantics};
use ra_ap_ide_db::RootDatabase;
use super::items::Key;
use ra_ap_syntax::ast::{self, AstNode, BinaryOp, HasArgList, HasName, UnaryOp};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

use super::access::{self, Access};
use super::items::Index;
use super::program::{ItemId, ItemKind, Program, Wrapper};
use super::types::Types;

const PASSES: [&str; 32] = [
    "Ok",
    "Some",
    "as_deref",
    "as_deref_mut",
    "as_mut",
    "as_mut_slice",
    "as_path",
    "as_ref",
    "as_slice",
    "as_str",
    "borrow",
    "borrow_mut",
    "clone",
    "cloned",
    "copied",
    "deref",
    "deref_mut",
    "expect",
    "get",
    "get_mut",
    "into_inner",
    "load",
    "lock",
    "read",
    "replace",
    "set",
    "store",
    "swap",
    "take",
    "to_owned",
    "unwrap",
    "write",
];

const OVERWRITES: [&str; 5] = ["replace", "set", "store", "swap", "take"];

pub struct Forwarder {
    pub item: ItemId,
    pub target: ItemId,
    pub fields: Vec<ItemId>,
}

pub struct Wrappers {
    pub forwarder: Option<Forwarder>,
    pub accessor: Option<Wrapper>,
}

#[derive(Default)]
struct Op {
    field: Option<ItemId>,
    hir: Option<ra_ap_hir::Field>,
    lent: bool,
    shared_borrow: bool,
    write: bool,
}

#[derive(Default)]
struct Effects {
    ops: BTreeMap<String, Op>,
    lends_to_write: bool,
    computes: bool,
    disqualified: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Passing {
    Owned,
    Shared,
    Exclusive,
}

pub struct Context<'a, 'db> {
    pub sema: &'a Semantics<'db, RootDatabase>,
    pub index: &'a Index,
    pub program: &'a Program,
}

struct Function<'a, 'db> {
    context: &'a Context<'a, 'db>,
    params: Vec<String>,
    receiver: bool,
}

pub fn wrappers(context: &Context<'_, '_>, item: ItemId, function: &ast::Fn) -> Wrappers {
    let none = Wrappers {
        forwarder: None,
        accessor: None,
    };
    let Some(body) = function.body() else {
        return none;
    };
    let reader = Function {
        context,
        params: function
            .param_list()
            .into_iter()
            .flat_map(|list| list.params())
            .filter_map(|param| match param.pat()? {
                ast::Pat::IdentPat(binding) => Some(binding.name()?.text().to_string()),
                _ => None,
            })
            .collect(),
        receiver: function.param_list().and_then(|list| list.self_param()).is_some(),
    };
    let mut effects = Effects::default();
    reader.effects(body.syntax(), &mut effects);
    let forwarder = reader
        .forwarding(&body)
        .and_then(|(target, fields)| reader.forwarder(item, &target, &fields));
    let accessor = (!effects.computes && !effects.disqualified && !effects.ops.is_empty())
        .then(|| reader.accessor(item, function, &effects))
        .flatten();
    Wrappers {
        forwarder,
        accessor,
    }
}

fn unwrapped(mut node: ast::Expr) -> ast::Expr {
    loop {
        let inner = match &node {
            ast::Expr::RefExpr(reference) => reference.expr(),
            ast::Expr::PrefixExpr(prefix) if prefix.op_kind() == Some(UnaryOp::Deref) => prefix.expr(),
            ast::Expr::TryExpr(attempt) => attempt.expr(),
            ast::Expr::AwaitExpr(wait) => wait.expr(),
            ast::Expr::ParenExpr(group) => group.expr(),
            _ => None,
        };
        match inner {
            Some(inner) => node = inner,
            None => return node,
        }
    }
}

fn single_name(expression: &ast::Expr) -> Option<String> {
    let ast::Expr::PathExpr(path) = expression else {
        return None;
    };
    let path = path.path()?;
    if path.qualifier().is_some() {
        return None;
    }
    Some(path.segment()?.name_ref()?.text().to_string())
}

fn last_name(expression: &ast::Expr) -> String {
    match expression {
        ast::Expr::PathExpr(path) => path
            .path()
            .and_then(|path| path.segment())
            .and_then(|segment| segment.name_ref())
            .map_or_default(|name| name.text().to_string()),
        _ => String::new(),
    }
}

impl Function<'_, '_> {
    fn is_param(&self, expression: &ast::Expr) -> bool {
        single_name(expression).is_some_and(|name| self.params.contains(&name))
    }

    fn is_self(&self, expression: &ast::Expr) -> bool {
        self.receiver && single_name(expression).as_deref() == Some("self")
    }

    fn self_field(&self, expression: &ast::Expr) -> Option<ast::FieldExpr> {
        let ast::Expr::FieldExpr(field) = expression else {
            return None;
        };
        let base = unwrapped(field.expr()?);
        self.is_self(&base).then(|| field.clone())
    }

    fn effects(&self, root: &SyntaxNode, effects: &mut Effects) {
        let mut stack = vec![root.clone()];
        while let Some(node) = stack.pop() {
            if &node != root && ast::Item::can_cast(node.kind()) {
                continue;
            }
            self.effect(&node, effects);
            stack.extend(node.children());
        }
    }

    fn effect(&self, node: &SyntaxNode, effects: &mut Effects) {
        match node.kind() {
            SyntaxKind::BIN_EXPR => {
                let op = ast::BinExpr::cast(node.clone()).and_then(|bin| bin.op_kind());
                if !matches!(op, Some(BinaryOp::Assignment { op: None })) {
                    effects.computes = true;
                }
            }
            SyntaxKind::PREFIX_EXPR => {
                if ast::PrefixExpr::cast(node.clone()).and_then(|prefix| prefix.op_kind())
                    != Some(UnaryOp::Deref)
                {
                    effects.computes = true;
                }
            }
            SyntaxKind::IF_EXPR
            | SyntaxKind::MATCH_EXPR
            | SyntaxKind::LOOP_EXPR
            | SyntaxKind::WHILE_EXPR
            | SyntaxKind::FOR_EXPR => effects.computes = true,
            SyntaxKind::MACRO_CALL => {
                let name = ast::MacroCall::cast(node.clone())
                    .and_then(|call| call.path())
                    .and_then(|path| path.segment())
                    .and_then(|segment| segment.name_ref())
                    .map(|name| name.text().to_string());
                if name.as_deref() != Some("vec") {
                    effects.computes = true;
                }
            }
            SyntaxKind::CALL_EXPR => {
                if let Some(callee) = ast::CallExpr::cast(node.clone()).and_then(|call| call.expr()) {
                    let parameter = self.is_param(&callee);
                    effects.computes |= !parameter && !PASSES.contains(&last_name(&callee).as_str());
                    effects.lends_to_write |= parameter;
                }
            }
            SyntaxKind::METHOD_CALL_EXPR => {
                if let Some(call) = ast::MethodCallExpr::cast(node.clone()) {
                    self.method(&call, effects);
                }
            }
            SyntaxKind::FIELD_EXPR => {
                if let Some(field) = ast::FieldExpr::cast(node.clone()) {
                    self.field(&field, effects);
                }
            }
            _ => {}
        }
    }

    fn method(&self, call: &ast::MethodCallExpr, effects: &mut Effects) {
        let name = call.name_ref().map_or_default(|name| name.text().to_string());
        effects.computes |= !PASSES.contains(&name.as_str());
        if !OVERWRITES.contains(&name.as_str()) {
            return;
        }
        let Some(field) = call
            .receiver()
            .map(unwrapped)
            .and_then(|receiver| self.self_field(&receiver))
        else {
            return;
        };
        let arguments: Vec<ast::Expr> = call.arg_list().into_iter().flat_map(|list| list.args()).collect();
        if arguments.is_empty() || arguments.iter().any(|argument| self.stores_param(argument)) {
            effects.lends_to_write = true;
            let op = self.op(effects, &field);
            op.write = true;
        } else {
            effects.disqualified = true;
        }
    }

    fn field(&self, field: &ast::FieldExpr, effects: &mut Effects) {
        if self.self_field(&ast::Expr::FieldExpr(field.clone())).is_none() {
            return;
        }
        let node = field.syntax();
        let called = node
            .parent()
            .and_then(ast::CallExpr::cast)
            .and_then(|call| call.expr())
            .is_some_and(|callee| callee.syntax() == node);
        if called {
            return;
        }
        if access::reaches_inside(node) {
            effects.disqualified = true;
        } else if let Some(assignment) = access::assignment(node) {
            let plain = matches!(assignment.op_kind(), Some(BinaryOp::Assignment { op: None }));
            if plain && assignment.rhs().is_some_and(|value| self.stores_param(&value)) {
                let op = self.op(effects, field);
                op.write = true;
            } else {
                effects.disqualified = true;
            }
        } else {
            let mode = access::place(node).unwrap_or(Access::CopyOrRead);
            let op = self.op(effects, field);
            op.shared_borrow |= mode == Access::SharedBorrow;
            op.lent |= matches!(mode, Access::MethodCall | Access::Work);
        }
    }

    fn op<'e>(&self, effects: &'e mut Effects, field: &ast::FieldExpr) -> &'e mut Op {
        let name = field.name_ref().map_or_default(|name| name.text().to_string());
        let hir = self.context.sema.resolve_field(field).and_then(either::Either::left);
        let resolved = hir.and_then(|hir| self.context.index.items.get(&Key::Field(hir)).copied());
        let op = effects.ops.entry(name).or_default();
        if op.field.is_none() {
            op.field = resolved;
            op.hir = hir;
        }
        op
    }

    fn resolve_field(&self, field: &ast::FieldExpr) -> Option<ItemId> {
        let resolved = self.context.sema.resolve_field(field)?.left()?;
        self.context.index.items.get(&Key::Field(resolved)).copied()
    }

    fn stores_param(&self, expression: &ast::Expr) -> bool {
        let expression = match expression {
            ast::Expr::RefExpr(_) | ast::Expr::PrefixExpr(_) | ast::Expr::TryExpr(_) | ast::Expr::AwaitExpr(_) | ast::Expr::ParenExpr(_) => {
                unwrapped(expression.clone())
            }
            _ => expression.clone(),
        };
        match &expression {
            ast::Expr::CallExpr(call) => {
                let Some(callee) = call.expr() else {
                    return false;
                };
                let arguments: Vec<ast::Expr> = call.arg_list().into_iter().flat_map(|list| list.args()).collect();
                PASSES.contains(&last_name(&callee).as_str())
                    && matches!(arguments.as_slice(), [argument] if self.stores_param(argument))
            }
            ast::Expr::MethodCallExpr(call) => {
                let name = call.name_ref().map_or_default(|name| name.text().to_string());
                PASSES.contains(&name.as_str())
                    && call.receiver().is_some_and(|receiver| self.stores_param(&receiver))
            }
            _ => self.is_param(&expression),
        }
    }

    fn forwarding(&self, body: &ast::BlockExpr) -> Option<(ast::Expr, Vec<ast::FieldExpr>)> {
        let list = body.stmt_list()?;
        let mut statements: Vec<Option<ast::Expr>> = list
            .statements()
            .filter_map(|statement| match statement {
                ast::Stmt::ExprStmt(statement) => match statement.expr() {
                    Some(ast::Expr::Literal(_)) => None,
                    expression => Some(expression),
                },
                ast::Stmt::LetStmt(_) | ast::Stmt::Item(_) => Some(None),
            })
            .collect();
        statements.extend(list.tail_expr().map(Some));
        let [Some(statement)] = statements.as_slice() else {
            return None;
        };
        let call = match statement {
            ast::Expr::ReturnExpr(ret) => ret.expr()?,
            other => other.clone(),
        };
        let arguments: Vec<ast::Expr> = match &call {
            ast::Expr::CallExpr(call) => call.arg_list()?.args().collect(),
            ast::Expr::MethodCallExpr(call) => call.arg_list()?.args().collect(),
            _ => return None,
        };
        if !arguments.iter().all(|argument| {
            let value = unwrapped(argument.clone());
            self.is_param(&value) || self.is_self(&value)
        }) {
            return None;
        }
        let mut fields = Vec::new();
        if let ast::Expr::MethodCallExpr(method) = &call {
            let mut base = unwrapped(method.receiver()?);
            while let ast::Expr::FieldExpr(field) = &base {
                fields.push(field.clone());
                base = unwrapped(field.expr()?);
            }
            if !(self.is_self(&base) || fields.is_empty() && self.is_param(&base)) {
                return None;
            }
            fields.reverse();
        }
        Some((call, fields))
    }

    fn forwarder(&self, item: ItemId, call: &ast::Expr, fields: &[ast::FieldExpr]) -> Option<Forwarder> {
        let sema = self.context.sema;
        let program = self.context.program;
        let (function, method) = match call {
            ast::Expr::CallExpr(call) => {
                let ast::Expr::PathExpr(path) = call.expr()? else {
                    return None;
                };
                match sema.resolve_path(&path.path()?)? {
                    PathResolution::Def(ra_ap_hir::ModuleDef::Function(function)) => (function, false),
                    _ => return None,
                }
            }
            ast::Expr::MethodCallExpr(call) => (sema.resolve_method_call(call)?, true),
            _ => return None,
        };
        let target = *self.context.index.items.get(&Key::Function(function))?;
        let target_item = program.item(target);
        if target == item || target_item.kind != ItemKind::Function {
            return None;
        }
        if method && target_item.parent.is_none() {
            return None;
        }
        let mut field_items = Vec::new();
        if !fields.is_empty() {
            let parent = program.item(item).parent?;
            if program.item(parent).kind != ItemKind::Type {
                return None;
            }
            for field in fields {
                let field = self.resolve_field(field)?;
                if program.item(field).kind != ItemKind::Field {
                    return None;
                }
                field_items.push(field);
            }
            if field_items.first().and_then(|&first| program.item(first).parent) != Some(parent) {
                return None;
            }
        }
        Some(Forwarder {
            item,
            target,
            fields: field_items,
        })
    }

    fn accessor(&self, item: ItemId, syntax: &ast::Fn, effects: &Effects) -> Option<Wrapper> {
        let sema = self.context.sema;
        let program = self.context.program;
        let db = sema.db;
        let entry = program.item(item);
        let parent = entry.parent?;
        if !entry.takes_self || program.item(parent).kind != ItemKind::Type {
            return None;
        }
        let function = sema.to_def(syntax)?;
        let passing = match syntax.param_list()?.self_param()?.kind() {
            ast::SelfParamKind::Owned => Passing::Owned,
            ast::SelfParamKind::Ref => Passing::Shared,
            ast::SelfParamKind::MutRef => Passing::Exclusive,
        };
        let types = Types {
            db,
            target: function.module(db).krate(db).to_display_target(db),
        };
        let ret = Some(function.ret_type(db)).filter(|ret| !ret.is_unit());
        let ret_parts = ret.as_ref().map_or_default(|ret| types.parts(ret));
        let mut written = ret_parts.clone();
        for param in function.params_without_self(db) {
            written.extend(types.parts(param.ty()));
        }
        let lends_to_write = effects.lends_to_write
            || ret_parts.iter().any(|part| {
                part.is_mutable_reference() || part.is_mutable_raw_ptr() || types.lends(part) == Some(true)
            });
        let writes = effects.ops.values().any(|op| op.write);
        let to_read = passing == Passing::Shared && !writes && !lends_to_write;
        let copies_out = passing == Passing::Shared
            && !writes
            && !lends_to_write
            && ret.is_some()
            && !ret_parts
                .iter()
                .any(|part| part.is_reference() || part.is_raw_ptr() || types.lends(part).is_some());
        let whole = passing == Passing::Owned;
        let mut lent = Vec::new();
        let mut copied = Vec::new();
        let mut stored = Vec::new();
        for op in effects.ops.values() {
            let field = op.field?;
            let entry = program.item(field);
            if entry.kind != ItemKind::Field || entry.parent != Some(parent) {
                return None;
            }
            if let Some(hir_field) = op.hir {
                let ty = hir_field.ty(db);
                if !types.mentioned(&written, &ty) {
                    return None;
                }
            }
            let stores_only = op.write && !op.lent && !op.shared_borrow;
            if stores_only && !stored.contains(&field) {
                stored.push(field);
            }
            let lends = !whole
                && !copies_out
                && !stores_only
                && (op.lent || op.write || (op.shared_borrow && !program.field(field).plain()));
            if lends {
                if !lent.contains(&field) {
                    lent.push(field);
                }
                copied.retain(|&other| other != field);
            } else if !lent.contains(&field) && !copied.contains(&field) {
                copied.push(field);
            }
        }
        stored.retain(|field| copied.contains(field));
        Some(Wrapper::Accessor {
            lent,
            copied,
            stored,
            to_read,
        })
    }
}
