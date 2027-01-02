//! Leaves out the parts of the standard library that a program never uses.
//!
//! A module of the standard library comes as a whole, also if a program only needs one function of it. Everything that
//! gets into the C code takes time to compile, and some modules need a whole library in C, such as SQLite.
//!
//! The same goes for `fields()` of an `impl Codable`. The compiler has read it already, and a program seldom calls it.

use std::collections::{HashMap, HashSet};

use crate::ast::BinaryOp;
use crate::ir::{IrConst, IrFormatPart, IrFunction, IrInst, IrModule, IrPlace, LocalId, SHOW};
use crate::names::{is_std, note_missed, outermost};
use crate::types::{Type, TypeRegistry};

/// Finds what is used, beginning with the code of the program itself.
struct Search<'a> {
    registry: &'a TypeRegistry,
    functions: HashMap<&'a str, &'a IrFunction>,
    /// The types in the fields of each struct and enum.
    fields: HashMap<&'a str, Vec<&'a Type>>,
    used: HashSet<&'a str>,
    /// The functions that are used, but not searched yet.
    open: Vec<&'a IrFunction>,
    /// One that is used, but wasn't checked.
    missed: Option<String>,
}

impl<'a> Search<'a> {
    fn function(&mut self, name: &str) {
        if self.registry.left_out.contains(name) {
            self.missed.get_or_insert(name.to_string());
        }
        if let Some(&function) = self.functions.get(name)
            && self.used.insert(&function.name)
        {
            self.open.push(function);
        }
    }

    /// The functions that show a value of this type.
    fn shown(&mut self, ty: &Type) {
        for owner in self.registry.shown(ty) {
            let Some(string) = self.registry.own_string(&owner) else { continue };
            let first = format!("{owner}.{string}");
            let second = format!("{first}{SHOW}");
            self.function(if self.functions.contains_key(&second[..]) { &second } else { &first });
        }
    }

    fn named_type(&mut self, name: &str) {
        let Some((&name, fields)) = self.fields.get_key_value(name) else {
            return;
        };
        let fields = fields.clone();
        if !self.used.insert(name) {
            return;
        }
        // The C code calls these without a call in the program: at the end of a value, to compare two of them, and to
        // look for a key.
        self.function(&format!("{name}.close"));
        // See `compared` for one that wasn't checked because nothing seems to compare two of them.
        let equals = format!("{name}.equals");
        if !self.registry.left_out.contains(&equals) {
            self.function(&equals);
        }
        if let Some((key, _)) = self.registry.own_key(name, &[]) {
            self.function(&key);
        }
        for ty in fields {
            self.ty(ty);
        }
    }

    fn ty(&mut self, ty: &Type) {
        match ty {
            Type::Struct(name) | Type::Enum(name) => self.named_type(name),
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Range(inner) => self.ty(inner),
            // Only C knows what is behind it, or it is a number or another pointer.
            Type::CPtr { .. } => {}
            Type::Ref { inner, .. } => self.ty(inner),
            Type::Map(first, second) | Type::Fallible { ok: first, err: second } => {
                self.ty(first);
                self.ty(second);
            }
            Type::Fn(function) => {
                function.params.iter().for_each(|param| self.ty(param));
                self.ty(&function.return_type);
                function.error_type.iter().for_each(|error| self.ty(error));
            }
            Type::Int(_)
            | Type::Float(_)
            | Type::Char
            | Type::Bool
            | Type::Str
            | Type::StrView
            | Type::Void
            | Type::Never
            | Type::Unknown
            | Type::Error => {}
        }
    }

    /// `function` compares two values of this type. `sides` are the locals with them. `data.get("a") == none` needs no `equals`.
    fn compared(&mut self, function: &IrFunction, ty: &Type, sides: &[LocalId]) {
        for owner in self.registry.compared(ty).by_equals {
            let equals = format!("{owner}.equals");
            if !self.registry.left_out.contains(&equals) || !sides.iter().any(|side| is_none(function, *side)) {
                self.function(&equals);
            }
        }
    }

    fn body(&mut self, function: &IrFunction) {
        function.params.iter().for_each(|(_, _, ty)| self.ty(ty));
        self.ty(&function.return_type);
        function.error_type.iter().for_each(|error| self.ty(error));
        function.locals.iter().for_each(|local| self.ty(&local.ty));
        for inst in function.blocks.iter().flat_map(|block| &block.insts) {
            let values = match inst {
                IrInst::Call { callee, .. } => {
                    callee.function().into_iter().for_each(|name| self.function(name));
                    continue;
                }
                IrInst::MakeClosure { function, .. } | IrInst::KeepClosure { function, .. } => {
                    self.function(function);
                    continue;
                }
                IrInst::AddFormat { parts, .. } => {
                    parts.iter().filter_map(IrFormatPart::value).for_each(|(_, ty)| self.shown(ty));
                    continue;
                }
                IrInst::Binary { op: BinaryOp::Eq | BinaryOp::NotEq, left, right, .. } => {
                    self.compared(function, &function.locals[*left].ty, &[*left, *right]);
                    continue;
                }
                IrInst::EqBehind { ty, left, right, .. } => {
                    self.compared(function, ty, &[*left, *right]);
                    continue;
                }
                IrInst::ListContains { elem_ty, .. } | IrInst::ArrayContains { elem_ty, .. } => {
                    self.compared(function, elem_ty, &[]);
                    continue;
                }
                IrInst::Const { value, .. } => std::slice::from_ref(value),
                IrInst::ListConst { values, .. } | IrInst::ArrayConst { values, .. } => values,
                _ => continue,
            };
            for value in values {
                if let IrConst::Function(name) = value {
                    self.function(name);
                }
            }
        }
    }
}

/// Whether a local is a written `none`, or a pointer to one.
fn is_none(function: &IrFunction, local: LocalId) -> bool {
    function.blocks.iter().flat_map(|block| &block.insts).any(|inst| match inst {
        IrInst::MakeNone { dst, .. } => *dst == local,
        IrInst::AddrOf { dst, place: IrPlace::Local(of), .. } => *dst == local && *of != local && is_none(function, *of),
        _ => false,
    })
}

/// True for the `fields()` that the compiler reads.
fn is_for_json(name: &str, registry: &TypeRegistry) -> bool {
    let mut all = registry.json_fields.iter();
    all.any(|(owner, fields)| {
        let of = name.strip_suffix(&fields.function[..]).and_then(|name| name.strip_suffix('.'));
        of.is_some_and(|of| registry.declared_name(of) == owner)
    })
}

/// Removes every function and type of the standard library that the program can't reach. False if it reaches a function
/// that wasn't checked (see `names::left_out`). Then the program has to be lowered again, after `Project::check_all`.
#[must_use]
pub fn remove_unused_std(module: &mut IrModule, registry: &TypeRegistry) -> bool {
    let structs = module.structs.iter().map(|s| (&s.name[..], s.fields.iter().map(|(_, ty)| ty).collect()));
    let enums = module.enums.iter().map(|e| {
        let fields = e.variants.iter().flat_map(|variant| &variant.fields);
        (&e.name[..], fields.map(|(_, ty)| ty).collect())
    });
    let mut search = Search {
        registry,
        functions: module.functions.iter().map(|f| (&f.name[..], f)).collect(),
        fields: structs.chain(enums).collect(),
        used: HashSet::new(),
        open: Vec::new(),
        missed: None,
    };
    // A closure belongs to whoever has written it. What is in one of the library is only used if its function is.
    let is_own = |name: &&String| !is_std(outermost(name)) && !is_for_json(name, registry);
    for name in module.functions.iter().map(|f| &f.name).filter(is_own) {
        search.function(name);
    }
    for name in module.structs.iter().map(|s| &s.name).chain(module.enums.iter().map(|e| &e.name)) {
        if !is_std(name) {
            search.named_type(name);
        }
    }
    module.tests.iter().for_each(|test| search.body(&test.func));
    module.consts.iter().for_each(|constant| search.ty(&constant.ty));
    while let Some(function) = search.open.pop() {
        search.body(function);
    }

    if let Some(missed) = &search.missed {
        note_missed(missed);
        return false;
    }
    let used: HashSet<String> = search.used.into_iter().map(String::from).collect();
    module.functions.retain(|f| used.contains(&f.name));
    module.structs.retain(|s| used.contains(&s.name));
    module.enums.retain(|e| used.contains(&e.name));
    true
}
