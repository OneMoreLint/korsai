use std::collections::HashMap;

use ra_ap_hir::{Adt, InFile, Semantics};
use ra_ap_ide_db::RootDatabase;
use ra_ap_ide_db::defs::{Definition, NameClass, NameRefClass};
use ra_ap_syntax::ast::{self, AstNode, UnaryOp};
use ra_ap_syntax::{SyntaxKind, SyntaxNode};
use ra_ap_vfs::FileId as VfsFileId;

use super::access::{self, Access};
use super::body::{self, Forwarder};
use super::clock::{self, Clock};
use super::items::{Index, Key, Source};
use super::program::{ClockUse, ItemId, ItemKind, Program, Wrapper};
use super::tree::NodeId;
use crate::load::Role;

const MACRO_DEPTH: u8 = 32;

pub enum Place {
    Known(super::program::FileId),
    Included(VfsFileId),
}

pub struct Raw {
    pub place: Place,
    pub line: u32,
    pub from: NodeId,
    pub holder: Option<ItemId>,
    pub item: ItemId,
    pub access: Access,
    pub result: Option<Access>,
    pub test: bool,
}

pub struct Unresolved {
    pub from: NodeId,
    pub holder_type: Option<ItemId>,
    pub member: String,
    pub is_call: bool,
}

pub struct Included {
    pub file: VfsFileId,
    pub module: NodeId,
    pub test: bool,
}

#[derive(Default)]
pub struct Found {
    pub references: Vec<Raw>,
    pub forwarders: Vec<Forwarder>,
    pub accessors: Vec<(ItemId, Wrapper)>,
    pub unresolved: Vec<Unresolved>,
    pub clocks: Vec<(Place, ClockUse)>,
    pub included: Vec<Included>,
}

#[derive(Clone, Copy)]
struct Context {
    module: NodeId,
    holder: Option<ItemId>,
    test: bool,
    depth: u8,
}

struct Timed {
    call: &'static str,
    clock: Clock,
    line: u32,
    place: Place,
    holder: Option<ItemId>,
}

pub struct Walker<'a, 'db> {
    pub sema: &'a Semantics<'db, RootDatabase>,
    pub index: &'a Index,
    pub program: &'a Program,
    pub found: Found,
    timed: Vec<Timed>,
    paused: Vec<Option<ItemId>>,
    source: Option<Source>,
    lines: HashMap<VfsFileId, Vec<u32>>,
}

impl<'a, 'db> Walker<'a, 'db> {
    pub fn new(sema: &'a Semantics<'db, RootDatabase>, index: &'a Index, program: &'a Program) -> Self {
        Walker {
            sema,
            index,
            program,
            found: Found::default(),
            timed: Vec::new(),
            paused: Vec::new(),
            source: None,
            lines: HashMap::new(),
        }
    }

    pub fn walk(&mut self, source: Source) {
        self.source = Some(source);
        let file = self.sema.attach_first_edition(source.vfs);
        if !source.direct {
            return;
        }
        let syntax = self.sema.parse(file);
        let test = self.program.file(source.file).test;
        let context = Context {
            module: source.module,
            holder: None,
            test,
            depth: 0,
        };
        let mut stack = vec![(syntax.syntax().clone(), context)];
        while let Some((node, context)) = stack.pop() {
            let Some(context) = self.enter(&node, context, &mut stack) else {
                continue;
            };
            let children: Vec<SyntaxNode> = node.children().collect();
            stack.extend(children.into_iter().rev().map(|child| (child, context)));
        }
        self.settle_clocks();
    }

    fn enter(
        &mut self,
        node: &SyntaxNode,
        mut context: Context,
        stack: &mut Vec<(SyntaxNode, Context)>,
    ) -> Option<Context> {
        let sema = self.sema;
        match node.kind() {
            SyntaxKind::USE | SyntaxKind::ATTR | SyntaxKind::VISIBILITY => return None,
            SyntaxKind::MODULE => {
                let module = ast::Module::cast(node.clone())?;
                module.item_list()?;
                let def = sema.to_def(&module)?;
                let id = *self.index.modules.get(&def)?;
                context.module = id;
                context.holder = None;
                context.test = context.test || self.program.tree.is_test(id);
            }
            SyntaxKind::MACRO_CALL => {
                if context.depth < MACRO_DEPTH
                    && let Some(call) = ast::MacroCall::cast(node.clone())
                    && let Some(expansion) = sema.expand_macro_call(&call)
                {
                    let mut inner = context;
                    inner.depth += 1;
                    stack.push((expansion.value, inner));
                }
                return None;
            }
            SyntaxKind::NAME_REF => {
                if let Some(name) = ast::NameRef::cast(node.clone()) {
                    self.name_ref(&name, context);
                }
                return None;
            }
            SyntaxKind::NAME => {
                if let Some(name) = ast::Name::cast(node.clone()) {
                    self.pattern_shorthand(&name, context);
                }
                return None;
            }
            SyntaxKind::FN => {
                let function = ast::Fn::cast(node.clone())?;
                if let Some(id) = sema
                    .to_def(&function)
                    .and_then(|def| self.index.items.get(&Key::Function(def)).copied())
                {
                    self.hold(&mut context, id);
                    if clock::starts_paused(&function) {
                        self.paused.push(Some(id));
                    }
                    if !self.program.item(id).trait_impl {
                        let reader = body::Context {
                            sema,
                            index: self.index,
                            program: self.program,
                        };
                        let wrappers = body::wrappers(&reader, id, &function);
                        self.found.forwarders.extend(wrappers.forwarder);
                        self.found
                            .accessors
                            .extend(wrappers.accessor.map(|wrapper| (id, wrapper)));
                    }
                }
            }
            SyntaxKind::IMPL => context.holder = None,
            _ => {
                if let Some(key) = self.item_key(node)
                    && let Some(&id) = self.index.items.get(&key)
                {
                    self.hold(&mut context, id);
                }
            }
        }
        Some(context)
    }

    fn hold(&self, context: &mut Context, id: ItemId) {
        context.holder = Some(id);
        context.test = context.test || self.program.item(id).is_test();
    }

    fn item_key(&self, node: &SyntaxNode) -> Option<Key> {
        let sema = self.sema;
        let key = match node.kind() {
            SyntaxKind::STRUCT => Key::Adt(Adt::Struct(sema.to_def(&ast::Struct::cast(node.clone())?)?)),
            SyntaxKind::ENUM => Key::Adt(Adt::Enum(sema.to_def(&ast::Enum::cast(node.clone())?)?)),
            SyntaxKind::UNION => Key::Adt(Adt::Union(sema.to_def(&ast::Union::cast(node.clone())?)?)),
            SyntaxKind::TRAIT => Key::Trait(sema.to_def(&ast::Trait::cast(node.clone())?)?),
            SyntaxKind::TYPE_ALIAS => Key::TypeAlias(sema.to_def(&ast::TypeAlias::cast(node.clone())?)?),
            SyntaxKind::CONST => Key::Const(sema.to_def(&ast::Const::cast(node.clone())?)?),
            SyntaxKind::STATIC => Key::Static(sema.to_def(&ast::Static::cast(node.clone())?)?),
            SyntaxKind::VARIANT => Key::Variant(sema.to_def(&ast::Variant::cast(node.clone())?)?),
            SyntaxKind::RECORD_FIELD => Key::Field(sema.to_def(&ast::RecordField::cast(node.clone())?)?),
            SyntaxKind::TUPLE_FIELD => Key::Field(sema.to_def(&ast::TupleField::cast(node.clone())?)?),
            _ => return None,
        };
        Some(key)
    }

    fn name_ref(&mut self, name: &ast::NameRef, context: Context) {
        if is_qualifier(name) || self.written_by_another_package(name.syntax(), context) {
            return;
        }
        let class = NameRefClass::classify(self.sema, name);
        let definition = match class {
            Some(NameRefClass::Definition(definition, _)) => definition,
            Some(NameRefClass::FieldShorthand { field_ref, .. }) => Definition::Field(field_ref),
            Some(NameRefClass::ExternCrateShorthand { .. }) => return,
            None => {
                if !context.test {
                    self.unresolved(name, context);
                }
                return;
            }
        };
        if let Definition::Function(function) = definition
            && context.test
            && self.source.is_some_and(|source| source.role != Role::Bench)
            && !self.index.members.contains(&function.module(self.sema.db).krate(self.sema.db))
            && let Some((call, clock)) = clock::keeping_time(self.sema.db, function)
            && !clock::waits_zero(name)
            && let Some((place, line, _)) = self.position(name.syntax(), context)
        {
            self.timed.push(Timed {
                call,
                clock,
                line,
                place,
                holder: context.holder,
            });
        }
        let Some(item) = Key::of(definition).and_then(|key| self.index.items.get(&key).copied()) else {
            return;
        };
        let access = access::of(name);
        let result = access::result(name);
        self.reference(name.syntax(), item, access, result, context);
    }

    fn written_by_another_package(&self, syntax: &SyntaxNode, context: Context) -> bool {
        if context.depth == 0 {
            return false;
        }
        let db = self.sema.db;
        let Some((range, origin)) = InFile::new(self.sema.hir_file_for(syntax), syntax).original_file_range_opt(db)
        else {
            return false;
        };
        if origin.is_root() {
            return false;
        }
        let tree = &self.program.tree;
        let written = self
            .index
            .files
            .get(&range.file_id.file_id(db))
            .map(|&file| self.program.file(file).module);
        written.and_then(|module| tree.package_of(module)) != tree.package_of(context.module)
    }

    fn pattern_shorthand(&mut self, name: &ast::Name, context: Context) {
        if self.written_by_another_package(name.syntax(), context) {
            return;
        }
        let Some(field) = name
            .syntax()
            .parent()
            .and_then(ast::IdentPat::cast)
            .and_then(|binding| ast::RecordPatField::cast(binding.syntax().parent()?))
        else {
            return;
        };
        let Some(NameClass::PatFieldShorthand { field_ref, .. }) = NameClass::classify(self.sema, name) else {
            return;
        };
        let Some(&item) = self.index.items.get(&Key::Field(field_ref)) else {
            return;
        };
        let access = access::pattern_field(&field);
        self.reference(name.syntax(), item, access, None, context);
    }

    fn reference(
        &mut self,
        syntax: &SyntaxNode,
        item: ItemId,
        access: Access,
        result: Option<Access>,
        context: Context,
    ) {
        let Some((place, line, context)) = self.position(syntax, context) else {
            return;
        };
        self.found.references.push(Raw {
            place,
            line,
            from: context.module,
            holder: context.holder,
            item,
            access,
            result,
            test: context.test,
        });
    }

    fn position(&mut self, syntax: &SyntaxNode, mut context: Context) -> Option<(Place, u32, Context)> {
        let range = self.sema.original_range(syntax);
        let file = range.file_id.file_id(self.sema.db);
        let line = self.line(file, u32::from(range.range.start()));
        let place = if let Some(&known) = self.index.files.get(&file) {
            if self.source.is_some_and(|source| source.file != known) {
                let owner = self.index.source(known)?;
                if owner.direct {
                    return None;
                }
                let file = self.program.file(known);
                context.module = file.module;
                context.test = file.test || context.holder.is_some_and(|holder| self.program.item(holder).is_test());
            }
            Place::Known(known)
        } else {
            if !self.found.included.iter().any(|included| included.file == file) {
                self.found.included.push(Included {
                    file,
                    module: context.module,
                    test: context.test,
                });
            }
            Place::Included(file)
        };
        Some((place, line, context))
    }

    fn line(&mut self, file: VfsFileId, offset: u32) -> u32 {
        let db = self.sema.db;
        let starts = self.lines.entry(file).or_insert_with(|| {
            let index = ra_ap_ide_db::line_index(db, file);
            let mut starts = Vec::new();
            let mut line = 0;
            while let Some(range) = index.line(line) {
                starts.push(u32::from(range.start()));
                line += 1;
            }
            starts
        });
        let line = starts.partition_point(|&start| start <= offset);
        u32::try_from(line).unwrap_or(u32::MAX).max(1)
    }

    fn unresolved(&mut self, name: &ast::NameRef, context: Context) {
        let Some(parent) = name.syntax().parent() else {
            return;
        };
        let (receiver, is_call) = if let Some(field) = ast::FieldExpr::cast(parent.clone()) {
            (field.expr(), false)
        } else if let Some(call) = ast::MethodCallExpr::cast(parent) {
            (call.receiver(), true)
        } else {
            return;
        };
        let Some(receiver) = receiver.map(peel) else {
            return;
        };
        if let ast::Expr::PathExpr(path) = &receiver
            && let Some(path) = path.path()
        {
            if path.qualifier().is_none()
                && path.segment().and_then(|segment| segment.name_ref()).is_some_and(|name| name.text() == "self")
            {
                return;
            }
            let local = matches!(
                self.sema.resolve_path(&path),
                Some(ra_ap_hir::PathResolution::Local(_))
            );
            if !local && !is_call {
                return;
            }
        }
        if self.external(&receiver) {
            return;
        }
        let holder_type = context.holder.and_then(|holder| self.enclosing_type(holder));
        self.found.unresolved.push(Unresolved {
            from: context.module,
            holder_type,
            member: name.text().to_string(),
            is_call,
        });
    }

    fn external(&self, receiver: &ast::Expr) -> bool {
        let Some(info) = self.sema.type_of_expr(receiver) else {
            return false;
        };
        let mut ty = info.original.strip_references();
        loop {
            if let Some(element) = ty.as_slice() {
                ty = element.strip_references();
            } else if let Some((element, _)) = ty.as_array(self.sema.db) {
                ty = element.strip_references();
            } else {
                break;
            }
        }
        if ty.is_unknown() {
            return false;
        }
        ty.as_adt()
            .is_some_and(|adt| !self.index.items.contains_key(&Key::Adt(adt)))
    }

    fn enclosing_type(&self, mut item: ItemId) -> Option<ItemId> {
        for _ in 0..16 {
            let entry = self.program.item(item);
            if entry.kind == ItemKind::Type {
                return Some(item);
            }
            item = entry.parent?;
        }
        None
    }

    fn settle_clocks(&mut self) {
        let fakes: Vec<Option<ItemId>> = self
            .timed
            .iter()
            .filter(|timed| timed.clock == Clock::Fake)
            .map(|timed| timed.holder)
            .chain(self.paused.drain(..))
            .collect();
        for timed in self.timed.drain(..) {
            let under_fake = fakes.iter().any(|fake| match (fake, timed.holder) {
                (None, _) => true,
                (Some(fake), Some(holder)) => is_inside(self.program, holder, *fake),
                (Some(_), None) => false,
            });
            if timed.clock == Clock::Real && !under_fake {
                self.found.clocks.push((
                    timed.place,
                    ClockUse {
                        file: super::program::FileId::new(0),
                        line: timed.line,
                        holder: timed.holder,
                        call: timed.call,
                    },
                ));
            }
        }
    }
}

fn is_inside(program: &Program, item: ItemId, outer: ItemId) -> bool {
    std::iter::successors(Some(item), |&item| program.item(item).parent)
        .take(16)
        .any(|item| item == outer)
}

fn is_qualifier(name: &ast::NameRef) -> bool {
    name.syntax()
        .parent()
        .and_then(ast::PathSegment::cast)
        .is_some_and(|segment| {
            segment
                .parent_path()
                .syntax()
                .parent()
                .is_some_and(|outer| ast::Path::can_cast(outer.kind()))
        })
}

fn peel(mut expression: ast::Expr) -> ast::Expr {
    loop {
        let inner = match &expression {
            ast::Expr::RefExpr(reference) => reference.expr(),
            ast::Expr::PrefixExpr(prefix) if prefix.op_kind() == Some(UnaryOp::Deref) => prefix.expr(),
            ast::Expr::ParenExpr(group) => group.expr(),
            ast::Expr::TryExpr(attempt) => attempt.expr(),
            ast::Expr::AwaitExpr(wait) => wait.expr(),
            _ => None,
        };
        match inner {
            Some(inner) => expression = inner,
            None => return expression,
        }
    }
}
