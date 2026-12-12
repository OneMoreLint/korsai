use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use ra_ap_cfg::{CfgAtom, CfgDiff};
use ra_ap_hir::{
    HirDisplay, Semantics,
    Adt, AssocItem, Const, Crate, Field, Function, HasAttrs, HasVisibility, Impl, Module, ModuleDef,
    EnumVariant, Static, Symbol, Trait, TypeAlias, Visibility, db::HirDatabase,
};
use ra_ap_ide_db::defs::Definition;
use ra_ap_ide_db::RootDatabase;
use ra_ap_paths::AbsPath;
use ra_ap_vfs::FileId as VfsFileId;

use super::program::{FieldFacts, File, FileId, Gate, Item, ItemId, ItemKind, Program};
use super::tree::{NodeId, NodeKind, Tree};
use super::types::Types;
use crate::load::{Loaded, Role};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Adt(Adt),
    Field(Field),
    Variant(EnumVariant),
    Function(Function),
    Const(Const),
    Static(Static),
    Trait(Trait),
    TypeAlias(TypeAlias),
    Impl(Impl),
}

impl Key {
    pub fn of(definition: Definition<'_>) -> Option<Key> {
        Some(match definition {
            Definition::Adt(it) => Key::Adt(it),
            Definition::Field(it) => Key::Field(it),
            Definition::EnumVariant(it) => Key::Variant(it),
            Definition::Function(it) => Key::Function(it),
            Definition::Const(it) => Key::Const(it),
            Definition::Static(it) => Key::Static(it),
            Definition::Trait(it) => Key::Trait(it),
            Definition::TypeAlias(it) => Key::TypeAlias(it),
            Definition::SelfType(it) => Key::Impl(it),
            _ => return None,
        })
    }
}

pub struct Index {
    pub items: HashMap<Key, ItemId>,
    pub modules: HashMap<Module, NodeId>,
    pub sources: Vec<Source>,
    pub files: HashMap<VfsFileId, FileId>,
    pub members: HashSet<Crate>,
}

impl Index {
    pub fn source(&self, file: FileId) -> Option<&Source> {
        self.sources.get(file.index()).filter(|source| source.file == file)
    }
}

#[derive(Clone, Copy)]
pub struct Source {
    pub vfs: VfsFileId,
    pub file: FileId,
    pub module: NodeId,
    pub role: Role,
    pub direct: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Declarations,
    Impls,
}

type ItemPath = (NodeId, Option<ItemId>, String, ItemKind);

struct Builder<'a> {
    db: &'a RootDatabase,
    sema: Semantics<'a, RootDatabase>,
    root: &'a AbsPath,
    program: Program,
    index: Index,
    own_test: Vec<bool>,
    scopes: Vec<bool>,
    occurrences: HashMap<Module, bool>,
    scope: bool,
    flags: HashMap<NodeId, (bool, bool)>,
    file_tests: Vec<bool>,
    krate: Option<Crate>,
    paths: HashMap<ItemPath, (ItemId, Crate)>,
}

pub fn build(loaded: &Loaded) -> (Program, Index) {
    let db = &loaded.db;
    let crates = member_crates(loaded);
    warm(db, &crates);
    let mut builder = Builder {
        db,
        sema: Semantics::new(db),
        root: &loaded.root,
        program: Program::default(),
        index: Index {
            items: HashMap::new(),
            modules: HashMap::new(),
            sources: Vec::new(),
            files: HashMap::new(),
            members: crates.iter().map(|&(krate, ..)| krate).collect(),
        },
        own_test: Vec::new(),
        scopes: Vec::new(),
        occurrences: HashMap::new(),
        scope: false,
        flags: HashMap::new(),
        file_tests: Vec::new(),
        krate: None,
        paths: HashMap::new(),
    };
    let mut skipped = HashSet::new();
    for &(krate, ref package, role) in &crates {
        builder.modules(loaded, krate, package, role, &mut skipped);
    }
    builder.settle_direct();
    for pass in [Pass::Declarations, Pass::Impls] {
        for &(krate, ..) in &crates {
            for module in krate.modules(db) {
                builder.items(module, pass);
            }
        }
    }
    builder.finish()
}

fn warm(db: &RootDatabase, crates: &[(Crate, String, Role)]) {
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let db = db.clone();
            let next = &next;
            scope.spawn(move || {
                while let Some(&(krate, ..)) = crates.get(next.fetch_add(1, Ordering::Relaxed)) {
                    for module in krate.modules(&db) {
                        for declaration in module.declarations(&db) {
                            if let ModuleDef::Adt(adt) = declaration {
                                for field in adt_fields(&db, adt) {
                                    field.ty(&db);
                                }
                            }
                        }
                        for imp in module.impl_defs(&db) {
                            imp.self_ty(&db);
                            imp.items(&db);
                        }
                    }
                }
            });
        }
    });
}

fn adt_fields(db: &RootDatabase, adt: Adt) -> Vec<Field> {
    match adt {
        Adt::Struct(item) => item.fields(db),
        Adt::Union(item) => item.fields(db),
        Adt::Enum(item) => item.variants(db).into_iter().flat_map(|variant| variant.fields(db)).collect(),
    }
}

fn member_crates(loaded: &Loaded) -> Vec<(Crate, String, Role)> {
    let db = &loaded.db;
    let mut by_root: HashMap<VfsFileId, Crate> = HashMap::new();
    for krate in Crate::all(db) {
        by_root.entry(krate.root_file(db)).or_insert(krate);
    }
    loaded
        .targets
        .iter()
        .filter_map(|target| {
            let (file, _) = loaded.vfs.file_id(&target.root.clone().into())?;
            let krate = by_root.get(&file)?;
            Some((*krate, target.package.clone(), target.role))
        })
        .collect()
}

impl Builder<'_> {
    fn modules(
        &mut self,
        loaded: &Loaded,
        krate: Crate,
        package: &str,
        role: Role,
        skipped: &mut HashSet<Module>,
    ) {
        let db = self.db;
        let root = Tree::root();
        let package_node = self.program.tree.child(root, NodeKind::Package, package);
        let mut occurrence: HashMap<Module, bool> = HashMap::new();
        let mut modules = krate.modules(db);
        modules.sort_by_key(|module| module.path_to_root(db).len());
        for module in modules {
            let node = match module.parent(db) {
                None => package_node,
                Some(parent) => {
                    let Some(&parent_node) = self.index.modules.get(&parent) else {
                        continue;
                    };
                    let name = module
                        .name(db)
                        .map_or_default(|name| name.as_str().to_owned());
                    self.program.tree.child(parent_node, NodeKind::Module, &name)
                }
            };
            let test = role != Role::Normal
                || module.parent(db).is_some_and(|parent| {
                    occurrence.get(&parent).copied().unwrap_or(false)
                })
                || test_only(db, krate, module);
            occurrence.insert(module, test);
            self.occurrences.entry(module).or_insert(test);
            self.index.modules.entry(module).or_insert(node);
            let flags = self.flags.entry(node).or_default();
            if test {
                flags.1 = true;
            } else {
                flags.0 = true;
            }
            if module.is_inline(db) {
                if module.parent(db).is_some_and(|parent| skipped.contains(&parent)) {
                    skipped.insert(module);
                }
                continue;
            }
            let Some(file) = module.definition_source_file_id(db).file_id() else {
                continue;
            };
            let file = file.file_id(db);
            if self.index.files.contains_key(&file) {
                skipped.insert(module);
                continue;
            }
            let Some(path) = loaded.vfs.file_path(file).as_path().map(AbsPath::to_path_buf) else {
                continue;
            };
            let Some(relative) = path.strip_prefix(self.root) else {
                continue;
            };
            let id = FileId::new(self.program.files.len());
            self.program.files.push(File {
                path: relative.as_str().replace('\\', "/"),
                module: node,
                test: false,
                lines: line_count(path.as_ref()),
            });
            self.file_tests.push(test);
            self.index.files.insert(file, id);
            self.index.sources.push(Source {
                vfs: file,
                file: id,
                module: node,
                role,
                direct: false,
            });
        }
    }

    fn settle_direct(&mut self) {
        for at in 0..self.index.sources.len() {
            let Some(source) = self.index.sources.get(at) else {
                continue;
            };
            let first = self.sema.file_to_module_defs(source.vfs).next();
            let direct = first.is_some_and(|module| {
                self.index.modules.get(&module) == Some(&source.module)
                    && module
                        .definition_source_file_id(self.db)
                        .file_id()
                        .is_some_and(|file| file.file_id(self.db) == source.vfs)
            });
            if let Some(source) = self.index.sources.get_mut(at) {
                source.direct = direct;
            }
        }
    }

    fn items(&mut self, module: Module, pass: Pass) {
        let db = self.db;
        let Some(&owner) = self.index.modules.get(&module) else {
            return;
        };
        let krate = module.krate(db);
        self.krate = Some(krate);
        self.scope = self.occurrences.get(&module).copied().unwrap_or(false);
        if pass == Pass::Impls {
            for imp in module.impl_defs(db) {
                self.implementation(imp, owner, krate);
            }
            return;
        }
        for declaration in module.declarations(db) {
            let test = cfg_test_only(db, krate, declaration.attrs(db).cfgs(db));
            match declaration {
                ModuleDef::Adt(adt) => self.adt(adt, owner, test),
                ModuleDef::Trait(tr) => {
                    let name = tr.name(db).as_str().to_owned();
                    let id = self.add(Key::Trait(tr), &name, owner, ItemKind::Type, None, test);
                    for assoc in tr.items(db) {
                        self.assoc(assoc, &name, owner, Some(id), false);
                    }
                }
                ModuleDef::TypeAlias(alias) => {
                    let name = alias.name(db).as_str().to_owned();
                    self.add(Key::TypeAlias(alias), &name, owner, ItemKind::Type, None, test);
                }
                ModuleDef::Const(constant) => {
                    let name = constant
                        .name(db)
                        .map_or_else(|| "_".to_owned(), |name| name.as_str().to_owned());
                    self.add(Key::Const(constant), &name, owner, ItemKind::Constant, None, test);
                }
                ModuleDef::Static(item) => {
                    let name = item.name(db).as_str().to_owned();
                    self.add(Key::Static(item), &name, owner, ItemKind::Constant, None, test);
                }
                ModuleDef::Function(function) => {
                    let name = function.name(db).as_str().to_owned();
                    let test = test || function.is_test(db);
                    self.add(
                        Key::Function(function),
                        &name,
                        owner,
                        ItemKind::Function,
                        None,
                        test,
                    );
                }
                ModuleDef::Module(_)
                | ModuleDef::EnumVariant(_)
                | ModuleDef::BuiltinType(_)
                | ModuleDef::Macro(_) => {}
            }
        }
    }

    fn adt(&mut self, adt: Adt, owner: NodeId, test: bool) {
        let db = self.db;
        let name = adt.name(db).as_str().to_owned();
        let id = self.add(Key::Adt(adt), &name, owner, ItemKind::Type, None, test);
        let target = adt.module(db).krate(db).to_display_target(db);
        let types = Types { db, target };
        let fields = match adt {
            Adt::Struct(item) => item.fields(db),
            Adt::Union(item) => item.fields(db),
            Adt::Enum(item) => {
                for variant in item.variants(db) {
                    let variant_name = format!("{name}::{}", variant.name(db).as_str());
                    let parent = self.add(
                        Key::Variant(variant),
                        &variant_name,
                        owner,
                        ItemKind::Variant,
                        Some(id),
                        test,
                    );
                    for field in variant.fields(db) {
                        let field_name = format!("{variant_name}::{}", field.name(db).as_str());
                        let field_id = self.add(
                            Key::Field(field),
                            &field_name,
                            owner,
                            ItemKind::Field,
                            Some(parent),
                            test,
                        );
                        self.field_facts(field_id, field, &types);
                    }
                }
                Vec::new()
            }
        };
        for field in fields {
            let field_name = format!("{name}::{}", field.name(db).as_str());
            let field_id = self.add(
                Key::Field(field),
                &field_name,
                owner,
                ItemKind::Field,
                Some(id),
                test,
            );
            self.field_facts(field_id, field, &types);
        }
    }

    fn field_facts(&mut self, id: ItemId, field: Field, types: &Types<'_>) {
        let db = self.db;
        let ty = field.ty(db);
        let visible = !matches!(field.visibility(db), Visibility::Module(_, explicitness) if !explicitness.is_explicit());
        if let Some(item) = self.program.items.get_mut(id.index()) {
            item.field = Some(FieldFacts {
                shape: types.shape(&ty),
                may_escape: visible,
            });
        }
    }

    fn implementation(&mut self, imp: Impl, owner: NodeId, krate: Crate) {
        let db = self.db;
        let test = imp
            .attrs(db)
            .cfgs(db)
            .is_some_and(|cfg| cfg_test_only_expr(db, krate, cfg));
        let self_ty = imp.self_ty(db);
        let tree = &self.program.tree;
        let local = self_ty
            .strip_references()
            .as_adt()
            .and_then(|adt| self.index.items.get(&Key::Adt(adt)).copied())
            .filter(|&adt| tree.package_of(self.program.item(adt).owner) == tree.package_of(owner));
        let type_name = match self_ty.strip_references().as_adt() {
            Some(adt) => adt.name(db).as_str().to_owned(),
            None => self_ty
                .display(db, krate.to_display_target(db))
                .to_string(),
        };
        let trait_ = imp.trait_(db);
        let prefix = match trait_ {
            Some(tr) => format!("<{type_name} as {}>", tr.name(db).as_str()),
            None => type_name.clone(),
        };
        let impl_name = match trait_ {
            Some(_) => prefix.clone(),
            None => format!("impl {type_name}"),
        };
        let id = self.add(Key::Impl(imp), &impl_name, owner, ItemKind::Impl, local, test);
        let parent = local.unwrap_or(id);
        for assoc in imp.items(db) {
            self.assoc(assoc, &prefix, owner, Some(parent), trait_.is_some());
        }
    }

    fn assoc(
        &mut self,
        assoc: AssocItem,
        prefix: &str,
        owner: NodeId,
        parent: Option<ItemId>,
        trait_impl: bool,
    ) {
        let db = self.db;
        let krate = assoc.module(db).krate(db);
        let test = assoc
            .attrs(db)
            .cfgs(db)
            .is_some_and(|cfg| cfg_test_only_expr(db, krate, cfg));
        let (definition, name, kind, takes_self) = match assoc {
            AssocItem::Function(function) => (
                Key::Function(function),
                function.name(db).as_str().to_owned(),
                ItemKind::Function,
                function.has_self_param(db),
            ),
            AssocItem::Const(constant) => (
                Key::Const(constant),
                constant
                    .name(db)
                    .map_or_else(|| "_".to_owned(), |name| name.as_str().to_owned()),
                ItemKind::Constant,
                false,
            ),
            AssocItem::TypeAlias(alias) => (
                Key::TypeAlias(alias),
                alias.name(db).as_str().to_owned(),
                ItemKind::Type,
                false,
            ),
        };
        let id = self.add(definition, &format!("{prefix}::{name}"), owner, kind, parent, test);
        if let Some(item) = self.program.items.get_mut(id.index()) {
            item.trait_impl = trait_impl;
            item.takes_self = takes_self;
        }
    }

    fn add(
        &mut self,
        definition: Key,
        name: &str,
        owner: NodeId,
        kind: ItemKind,
        parent: Option<ItemId>,
        test: bool,
    ) -> ItemId {
        if let Some(&id) = self.index.items.get(&definition) {
            return id;
        }
        let path = (owner, parent, name.to_owned(), kind);
        if let Some(krate) = self.krate {
            match self.paths.get(&path) {
                Some(&(id, first)) if first != krate => {
                    self.index.items.insert(definition, id);
                    return id;
                }
                Some(_) => {}
                None => {
                    self.paths.insert(path, (ItemId::new(self.program.items.len()), krate));
                }
            }
        }
        let id = ItemId::new(self.program.items.len());
        self.program.items.push(Item {
            name: name.to_owned(),
            owner,
            kind,
            parent,
            trait_impl: false,
            takes_self: false,
            gate: Gate::Production,
            field: None,
        });
        self.own_test.push(test);
        self.scopes.push(self.scope);
        self.index.items.insert(definition, id);
        id
    }

    fn finish(mut self) -> (Program, Index) {
        let ids: Vec<NodeId> = self.program.tree.ids().collect();
        for node in ids {
            let (normal, test) = self.flags.get(&node).copied().unwrap_or_default();
            if self.program.tree.node(node).kind == NodeKind::Module {
                self.program.tree.set_test(node, test && !normal);
            }
        }
        let tree: &Tree = &self.program.tree;
        for (file, &occurrence) in self.program.files.iter_mut().zip(&self.file_tests) {
            file.test = occurrence || tree.is_test(file.module);
        }
        for index in 0..self.program.items.len() {
            let item = &self.program.items[index];
            let parent_test = item
                .parent
                .is_some_and(|parent| parent.index() < index && self.program.items[parent.index()].is_test());
            let scope_test = self.scopes.get(index).copied().unwrap_or(false) || tree.is_test(item.owner);
            let test = self.own_test.get(index).copied().unwrap_or(false) || parent_test || scope_test;
            self.program.items[index].gate = if scope_test {
                Gate::TestScope
            } else if test {
                Gate::TestItem
            } else {
                Gate::Production
            };
        }
        (self.program, self.index)
    }
}

fn test_only(db: &RootDatabase, krate: Crate, module: Module) -> bool {
    module.parent(db).is_some() && cfg_test_only(db, krate, module.attrs(db).cfgs(db))
}

fn cfg_test_only(db: &RootDatabase, krate: Crate, cfg: Option<&ra_ap_cfg::CfgExpr>) -> bool {
    cfg.is_some_and(|cfg| cfg_test_only_expr(db, krate, cfg))
}

pub fn cfg_test_only_expr(db: &dyn HirDatabase, krate: Crate, cfg: &ra_ap_cfg::CfgExpr) -> bool {
    let options = krate.cfg(db);
    if options.check(cfg) == Some(false) {
        return false;
    }
    let mut without = options.clone();
    without.apply_diff(CfgDiff::new(Vec::new(), vec![CfgAtom::Flag(Symbol::intern("test"))]));
    without.check(cfg) == Some(false)
}

fn line_count(path: &std::path::Path) -> usize {
    std::fs::read(path).map_or(0, |bytes| String::from_utf8_lossy(&bytes).lines().count())
}
