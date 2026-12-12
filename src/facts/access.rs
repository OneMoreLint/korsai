use ra_ap_syntax::ast::{self, AstNode, BinaryOp, HasArgList, UnaryOp};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    CopyOrRead,
    SharedBorrow,
    MethodCall,
    Work,
}

const COPIES: [&str; 5] = ["clone", "cloned", "copied", "to_owned", "load"];

const BORROWS: [&str; 8] = [
    "as_bytes", "as_deref", "as_path", "as_ref", "as_slice", "as_str", "borrow", "deref",
];

const MUTATES: [&str; 24] = [
    "append",
    "clear",
    "dedup",
    "drain",
    "extend",
    "extend_from_slice",
    "fill",
    "insert",
    "pop",
    "push",
    "remove",
    "resize",
    "retain",
    "reverse",
    "rotate_left",
    "rotate_right",
    "set",
    "sort",
    "sort_by",
    "sort_by_key",
    "splice",
    "split_off",
    "swap",
    "swap_remove",
];

pub fn method_call(name: &str, arguments: usize) -> Access {
    if COPIES.contains(&name) || (arguments == 0 && name == "get") {
        Access::CopyOrRead
    } else if BORROWS.contains(&name) {
        Access::SharedBorrow
    } else if MUTATES.contains(&name) {
        Access::Work
    } else {
        Access::MethodCall
    }
}

pub fn of(name: &ast::NameRef) -> Access {
    let Some(parent) = name.syntax().parent() else {
        return Access::CopyOrRead;
    };
    if let Some(field) = ast::FieldExpr::cast(parent.clone()) {
        return place(field.syntax()).unwrap_or(Access::CopyOrRead);
    }
    if let Some(call) = ast::MethodCallExpr::cast(parent.clone()) {
        return method_call(name.text(), arguments(&call));
    }
    if let Some(field) = ast::RecordPatField::cast(parent) {
        return pattern_field(&field);
    }
    if callee_of(name).is_some() {
        return Access::Work;
    }
    Access::CopyOrRead
}

pub fn pattern_field(field: &ast::RecordPatField) -> Access {
    match field.pat() {
        Some(ast::Pat::IdentPat(binding)) if binding.ref_token().is_some() && binding.mut_token().is_some() => {
            Access::Work
        }
        _ => Access::SharedBorrow,
    }
}

pub fn result(name: &ast::NameRef) -> Option<Access> {
    let call = callee_of(name)?;
    Some(place(&call).unwrap_or_else(|| {
        let reads = call.parent().is_some_and(|parent| {
            ast::FieldExpr::cast(parent.clone())
                .is_some_and(|field| field.expr().is_some_and(|base| base.syntax() == &call))
                || ast::PrefixExpr::cast(parent)
                    .is_some_and(|prefix| prefix.op_kind() == Some(UnaryOp::Deref))
        });
        if reads {
            Access::CopyOrRead
        } else {
            Access::SharedBorrow
        }
    }))
}

pub fn callee_of(name: &ast::NameRef) -> Option<SyntaxNode> {
    let parent = name.syntax().parent()?;
    if ast::MethodCallExpr::can_cast(parent.kind()) {
        return Some(parent);
    }
    let segment = ast::PathSegment::cast(parent)?;
    let path = segment.parent_path();
    if path.syntax().parent().is_some_and(|outer| ast::Path::can_cast(outer.kind())) {
        return None;
    }
    let expression = ast::PathExpr::cast(path.syntax().parent()?)?;
    let call = ast::CallExpr::cast(expression.syntax().parent()?)?;
    (call.expr()?.syntax() == expression.syntax()).then(|| call.syntax().clone())
}

pub fn arguments(call: &ast::MethodCallExpr) -> usize {
    call.arg_list().map_or(0, |list| list.args().count())
}

fn projects(parent: &SyntaxNode, node: &SyntaxNode) -> bool {
    match parent.kind() {
        SyntaxKind::PAREN_EXPR | SyntaxKind::TRY_EXPR | SyntaxKind::AWAIT_EXPR => true,
        SyntaxKind::FIELD_EXPR => first_child_expr(parent).as_ref() == Some(node),
        SyntaxKind::INDEX_EXPR => ast::IndexExpr::cast(parent.clone())
            .and_then(|index| index.base())
            .is_some_and(|base| base.syntax() == node),
        SyntaxKind::PREFIX_EXPR => {
            ast::PrefixExpr::cast(parent.clone()).and_then(|prefix| prefix.op_kind())
                == Some(UnaryOp::Deref)
        }
        _ => false,
    }
}

fn first_child_expr(node: &SyntaxNode) -> Option<SyntaxNode> {
    node.children().find(|child| ast::Expr::can_cast(child.kind()))
}

pub fn places(node: &SyntaxNode, through_borrows: bool) -> Vec<SyntaxNode> {
    let mut places = vec![node.clone()];
    let mut at = node.clone();
    while let Some(parent) = at.parent() {
        let wraps = through_borrows
            && matches!(parent.kind(), SyntaxKind::REF_EXPR | SyntaxKind::AWAIT_EXPR);
        if !(projects(&parent, &at) || wraps) {
            break;
        }
        places.push(parent.clone());
        at = parent;
    }
    places
}

pub fn assignment(node: &SyntaxNode) -> Option<ast::BinExpr> {
    let top = places(node, false).pop()?;
    let assign = ast::BinExpr::cast(top.parent()?)?;
    let is_assignment = matches!(assign.op_kind(), Some(BinaryOp::Assignment { .. }));
    (is_assignment && assign.lhs()?.syntax() == &top).then_some(assign)
}

pub fn reaches_inside(node: &SyntaxNode) -> bool {
    places(node, true)
        .iter()
        .skip(1)
        .any(|place| match place.kind() {
            SyntaxKind::INDEX_EXPR => true,
            SyntaxKind::FIELD_EXPR => !is_called(place),
            _ => false,
        })
}

fn is_called(node: &SyntaxNode) -> bool {
    node.parent()
        .and_then(ast::CallExpr::cast)
        .and_then(|call| call.expr())
        .is_some_and(|callee| callee.syntax() == node)
}

pub fn place(node: &SyntaxNode) -> Option<Access> {
    if assignment(node).is_some() {
        return Some(Access::Work);
    }
    let mut indexed = false;
    for place in places(node, false) {
        indexed |= place.kind() == SyntaxKind::INDEX_EXPR;
        let Some(parent) = place.parent() else {
            break;
        };
        if let Some(reference) = ast::RefExpr::cast(parent.clone()) {
            let writes = reference.mut_token().is_some() || reference.raw_token().is_some();
            return Some(if writes {
                Access::Work
            } else {
                Access::SharedBorrow
            });
        }
        if let Some(call) = ast::MethodCallExpr::cast(parent)
            && !indexed
            && call.receiver().is_some_and(|receiver| receiver.syntax() == &place)
        {
            let name = call.name_ref().map_or_default(|name| name.text().to_string());
            return Some(method_call(&name, arguments(&call)));
        }
    }
    indexed.then_some(Access::Work)
}
