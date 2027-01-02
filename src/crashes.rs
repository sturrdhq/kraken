//! Finds out which values have to be closed when a task crashes.
//!
//! In a program that starts tasks, a crash ends only its task, and everything that the task owned is
//! closed on the way out. For that, a value needs a guard in the C code, but only if something can crash
//! while the value is there. This file finds these values, so that all others cost nothing.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::{BinaryOp, UnaryOp};
use crate::closure_versions::names_in;
use crate::ir::{
    BlockId, DropPart, IrCallee, IrConst, IrFormatPart, IrFunction, IrInst, IrModule, IrPlace, IrTerm, IrWay, LocalId,
    Printed,
};
use crate::names::{main_number, module_of};
use crate::types::{ListOp, StructDef, TotalOp, Type, TypeRegistry};

/// Modules of the library whose functions are written in C. Their bodies in Kraken are empty.
const IN_C: [&str; 9] = ["clock", "compress", "exec", "fs", "net", "os", "sqlite", "sync", "tls"];

/// The functions that ask whom this computer trusts.
pub const ASK_SYSTEM: [&str; 2] = ["std/tls::Trust.system", "std/tls::TlsStream.connect"];

/// A value that is closed if something crashes while `flag` is true.
#[derive(Clone)]
pub struct Guard {
    pub local: LocalId,
    pub flag: LocalId,
    /// What is left to close if parts of the value can be moved away.
    pub parts: Option<Vec<DropPart>>,
}

impl Guard {
    /// The flags that say which parts are moved away already.
    pub fn gone(&self) -> BTreeSet<LocalId> {
        self.parts.iter().flatten().flat_map(|part| &part.unless).copied().collect()
    }

    /// The flags that it reads after a crash. In a function that never ends, no other code may read them.
    pub fn flags(&self) -> impl Iterator<Item = LocalId> {
        self.gone().into_iter().chain([self.flag])
    }
}

/// The values in `f` that change in place, like a list that grows. All others are only set as a whole.
pub fn changed_in_place(f: &IrFunction) -> HashSet<LocalId> {
    let place = |inst: &IrInst| match inst {
        IrInst::StorePlace { place, .. }
        | IrInst::AddrOf { place, mutable: true, .. }
        | IrInst::UnwrapSomeRef { place, mutable: true, .. }
        | IrInst::TakeOptional { place, .. }
        | IrInst::ListPush { list: place, .. }
        | IrInst::ListPop { list: place, .. }
        | IrInst::ListChange { list: place, .. }
        | IrInst::ListSwap { list: place, .. }
        | IrInst::Reserve { object: place, .. }
        | IrInst::ArraySwap { arr: place, .. }
        | IrInst::WriteNumber { data: place, .. }
        | IrInst::MapSet { map: place, .. }
        | IrInst::MapRemove { map: place, .. } => place.path_in_local().map(|(local, _)| local),
        _ => None,
    };
    f.blocks.iter().flat_map(|block| &block.insts).filter_map(place).collect()
}

pub struct Crashes<'a> {
    registry: &'a TypeRegistry,
    check_overflow: bool,
    /// The functions that never crash.
    calm: HashSet<&'a str>,
}

/// True if the program can start a task or catch a crash, so that a crash doesn't have to end everything.
pub fn starts_tasks(module: &IrModule, registry: &TypeRegistry, has_tls: bool) -> bool {
    let starts = |name: &str| {
        let template = template_of(registry, name);
        let module = module_of(template);
        let in_net = module == "std/net" || has_tls && module == "std/tls";
        template.starts_with("std/sync::spawn")
            || template.starts_with("std/sync::catch_panic")
            || in_net
                && [".park", ".park_with", "::park_to_try", ".park_writing_with"]
                    .iter()
                    .any(|end| template.ends_with(end))
    };
    if module.functions.iter().any(IrFunction::starts_task) {
        return true;
    }
    let functions = module.functions.iter().chain(module.tests.iter().map(|test| &test.func));
    functions.flat_map(|f| &f.blocks).flat_map(|block| &block.insts).any(|inst| match inst {
        IrInst::Call { callee: IrCallee::Function(name), .. } | IrInst::Const { value: IrConst::Function(name), .. } => starts(name),
        _ => false,
    })
}

/// The name under which a function was declared, also for a version of a generic one.
pub fn template_of<'a>(registry: &'a TypeRegistry, name: &'a str) -> &'a str {
    registry.written_from.get(name).map_or(name, String::as_str)
}

/// Whether a function is in a module of the standard library that is written in C.
pub fn is_in_c(registry: &TypeRegistry, name: &str) -> bool {
    let module = module_of(template_of(registry, name)).strip_prefix("std/");
    module.is_some_and(|module| IN_C.contains(&module))
}

/// The functions of `std/tls` that can run, for `has_tls` and `asks_system`. Others can be in the program too: a library
/// has functions that this program doesn't use.
///
/// `close`, `equals` and the functions of an `impl Debug` and `impl Hashable` count without looking for a value of their
/// type, because the C code calls these where the program only drops, compares or shows one, or looks for a key. Without a
/// `main` and without tests, everything counts.
pub fn tls_that_runs<'m>(module: &'m IrModule, registry: &TypeRegistry) -> HashSet<&'m str> {
    let is_tls = |name: &&str| module_of(name) == "std/tls";
    if !module.functions.iter().any(|f| is_tls(&&f.name[..])) {
        return HashSet::new();
    }
    let functions: HashMap<&str, &IrFunction> = module.functions.iter().map(|f| (&f.name[..], f)).collect();
    let is_called_in_c = |f: &&IrFunction| match f.name.rsplit_once('.') {
        Some((owner, "close")) => registry.closes_itself(owner),
        Some((owner, "equals")) => registry.has_equals(owner),
        Some(_) if registry.is_own_key(&f.name) => true,
        Some((owner, name)) => registry.own_string(owner).is_some_and(|own| name.starts_with(own)),
        None => false,
    };
    let starts = module.tests.iter().map(|test| &test.func).chain(module.functions.iter().filter(|f| main_number(&f.name).is_some()));
    let mut open: Vec<&IrFunction> = starts.collect();
    if open.is_empty() {
        open.extend(&module.functions);
    }
    open.extend(module.functions.iter().filter(is_called_in_c));
    let mut seen: HashSet<&str> = open.iter().map(|f| &f.name[..]).collect();
    while let Some(f) = open.pop() {
        open.extend(names_in(f).filter(|name| seen.insert(name)).filter_map(|name| functions.get(name)));
    }
    seen.retain(is_tls);
    seen
}

/// Whether the program can have a TLS connection. The library for that has 2 MB. A type that can hold a connection isn't
/// enough for it: closing one is a function of `std/tls` too, and it is always there. `runs` is from `tls_that_runs`.
///
/// `TlsStream`, `TlsServer` and `Trust` have private fields, so only a function of `std/tls` can make the first one. If
/// all that are left take one of them, none of these can ever run.
pub fn has_tls(module: &IrModule, registry: &TypeRegistry, runs: &HashSet<&str>) -> bool {
    let needs_one = |(_, _, ty): &(LocalId, String, Type)| {
        // A list or an optional can be empty, so they don't show that there is a value.
        let ty = match ty {
            Type::Ref { inner, .. } => inner,
            ty => ty,
        };
        let Type::Struct(name) = ty else {
            return false;
        };
        let has_private = |s: &StructDef| s.fields.iter().any(|(field, ..)| registry.private.contains_key(&format!("{name}.{field}")));
        module_of(name) == "std/tls" && registry.structs.get(name).is_some_and(has_private)
    };
    module.functions.iter().any(|f| runs.contains(&f.name[..]) && !f.params.iter().any(needs_one))
}

/// Whether the program can ask whom this computer trusts. On macOS that needs two frameworks, which take longer to load
/// than the rest of a small program. A server, or a program with its own list, never needs them.
pub fn asks_system(runs: &HashSet<&str>) -> bool {
    ASK_SYSTEM.iter().any(|name| runs.contains(name))
}

/// The functions that C calls and that can wait, each with whether C keeps it.
pub fn called_by_c_that_wait<'m>(module: &'m IrModule, registry: &TypeRegistry) -> HashMap<&'m str, bool> {
    let called = module.functions.iter().filter(|f| f.is_called_by_c());
    called.filter(|f| can_wait(module, registry, f)).map(|f| (&f.name[..], f.is_kept_by_c())).collect()
}

/// The functions that C calls with a closure that can change something, and where C can call the same closure again before
/// it is done: because the closure calls C itself, or because it waits and another task calls C.
pub fn called_again_by_c<'m>(
    module: &'m IrModule,
    registry: &TypeRegistry,
    waits: &HashMap<&str, bool>,
) -> HashSet<&'m str> {
    let can_change =
        |f: &&IrFunction| f.params.iter().any(|(_, _, ty)| ty.as_closure().is_some_and(|(mutable, _)| mutable));
    let called = module.functions.iter().filter(|f| f.is_called_by_c()).filter(can_change);
    let calls_c = |f: &IrFunction| {
        reached(module, registry, f).is_none_or(|names| names.iter().any(|name| registry.c_functions.contains(name)))
    };
    let again = |f: &&IrFunction| waits.contains_key(&f.name[..]) || calls_c(f);
    called.filter(again).map(|f| &f.name[..]).collect()
}

/// The functions that C calls with a closure that C can free, and where C can do that before they are done: in a function of
/// C that they call, or on another thread, once that knows how far they are. These are all that do more than compute.
pub fn freed_while_it_runs<'m>(module: &'m IrModule, registry: &TypeRegistry) -> HashSet<&'m str> {
    let frees =
        |f: &&IrFunction| f.starts.as_ref().is_some_and(|start| matches!(start.way, IrWay::FromC { frees: true, .. }));
    let called = module.functions.iter().filter(frees);
    called.filter(|f| !only_computes(module, registry, f)).map(|f| &f.name[..]).collect()
}

/// The functions that can have a `&` to a value of C: those that C calls with one, and everything that they can reach. C only
/// gives a `&` this way, because what a `*T` points to has to be copied first. `None` if these can be all.
pub fn gets_from_c(module: &IrModule, registry: &TypeRegistry) -> Option<HashSet<String>> {
    let is_given = |ty: &Type| match ty {
        Type::Optional(inner) => matches!(**inner, Type::Ref { .. }),
        ty => matches!(ty, Type::Ref { .. }) && ty.as_closure().is_none(),
    };
    let mut found = HashSet::new();
    for f in module.functions.iter().filter(|f| f.is_called_by_c() && f.params.iter().any(|(_, _, ty)| is_given(ty))) {
        found.insert(f.name.clone());
        found.extend(reached(module, registry, f)?);
    }
    Some(found)
}

/// Modules of the library that only compute, also where their functions are written in C.
const ONLY_COMPUTE: [&str; 2] = ["collections", "json"];

/// Whether nothing outside of `f`, which C calls, can see how far it is. So this is only true if everything that it does is
/// known to be harmless, also in the functions that it calls.
fn only_computes(module: &IrModule, registry: &TypeRegistry, f: &IrFunction) -> bool {
    let functions: HashMap<&str, &IrFunction> = module.functions.iter().map(|f| (&f.name[..], f)).collect();
    let is_seen = |f: &IrFunction| f.blocks.iter().flat_map(|block| &block.insts).any(can_be_seen);
    let is_ours = |name: &str| {
        let library = module_of(template_of(registry, name)).strip_prefix("std/");
        library.is_none_or(|library| ONLY_COMPUTE.contains(&library))
    };
    let is_harmless = |name: &String| {
        let f = functions.get(&name[..]).filter(|_| is_ours(name));
        f.is_some_and(|f| f.starts.is_none() && !is_seen(f))
    };
    f.params.iter().all(|(_, _, ty)| can_only_be_read(ty))
        && !is_seen(f)
        && reached(module, registry, f).is_some_and(|names| names.iter().all(is_harmless))
}

/// Whether a function that C calls can't write anything through a parameter of this type. C can see what it writes there.
fn can_only_be_read(ty: &Type) -> bool {
    match ty {
        Type::Int(_) | Type::Float(_) | Type::Bool | Type::Fn(_) => true,
        Type::Ref { mutable, .. } | Type::CPtr { mutable, .. } => !mutable,
        Type::Optional(inner) => can_only_be_read(inner),
        _ => false,
    }
}

/// Whether others can see that a function has come to `inst`: another thread, C code or another program. Such an
/// instruction does something outside of the variables of the function. The functions that it calls are looked at by
/// themselves. There is no arm for all others, so that a new instruction gets an answer too.
fn can_be_seen(inst: &IrInst) -> bool {
    match inst {
        IrInst::Print { .. } | IrInst::ReadFile { .. } => true,
        IrInst::AddFormat { printed, .. } => !matches!(printed, Printed::No),
        IrInst::Call { callee, .. } => match callee {
            IrCallee::Function(_) | IrCallee::Closure { .. } | IrCallee::Text(_) => false,
            IrCallee::List { function, .. } => function.is_none(),
            IrCallee::Value(_) => true,
        },
        // A panic here ends the program, so nothing uses the closure after that.
        IrInst::AssertFail { .. } | IrInst::NullFail { .. } => false,
        IrInst::MakeClosure { .. }
        | IrInst::KeepClosure { .. }
        | IrInst::Const { .. }
        | IrInst::CopyLocal { .. }
        | IrInst::SetFlag { .. }
        | IrInst::Unary { .. }
        | IrInst::Binary { .. }
        | IrInst::EqBehind { .. }
        | IrInst::SamePlace { .. }
        | IrInst::Cast { .. }
        | IrInst::AddrOf { .. }
        | IrInst::LoadPlace { .. }
        | IrInst::StorePlace { .. }
        | IrInst::MakeStruct { .. }
        | IrInst::MakeEnum { .. }
        | IrInst::EnumTag { .. }
        | IrInst::EnumField { .. }
        | IrInst::MakeSome { .. }
        | IrInst::MakeNone { .. }
        | IrInst::IsSome { .. }
        | IrInst::UnwrapSome { .. }
        | IrInst::UnwrapSomeRef { .. }
        | IrInst::TakeOptional { .. }
        | IrInst::MakeOk { .. }
        | IrInst::MakeErr { .. }
        | IrInst::IsOk { .. }
        | IrInst::UnwrapOk { .. }
        | IrInst::UnwrapErr { .. }
        | IrInst::ListNew { .. }
        | IrInst::ListConst { .. }
        | IrInst::ListInit { .. }
        | IrInst::ListPush { .. }
        | IrInst::ListPop { .. }
        | IrInst::ListChange { .. }
        | IrInst::Reserve { .. }
        | IrInst::ListLen { .. }
        | IrInst::ListGet { .. }
        | IrInst::ListEnd { .. }
        | IrInst::ListTotal { .. }
        | IrInst::ListContains { .. }
        | IrInst::ListJoin { .. }
        | IrInst::ListSwap { .. }
        | IrInst::ReadNumber { .. }
        | IrInst::WriteNumber { .. }
        | IrInst::ArrayInit { .. }
        | IrInst::ArrayConst { .. }
        | IrInst::ArrayRepeat { .. }
        | IrInst::ArrayGet { .. }
        | IrInst::ArrayContains { .. }
        | IrInst::ArraySwap { .. }
        | IrInst::MapNew { .. }
        | IrInst::MapSet { .. }
        | IrInst::MapGetOrInsert { .. }
        | IrInst::MapGet { .. }
        | IrInst::MapContains { .. }
        | IrInst::MapRemove { .. }
        | IrInst::MapLen { .. }
        | IrInst::MapNext { .. }
        | IrInst::MapEntry { .. }
        | IrInst::TextNext { .. }
        | IrInst::LinesNext { .. }
        | IrInst::SplitNext { .. }
        | IrInst::PartOf { .. }
        | IrInst::StrFromView { .. }
        | IrInst::StrAsView { .. }
        | IrInst::ViewAsStr { .. }
        | IrInst::StrLen { .. }
        | IrInst::StrTrim { .. }
        | IrInst::StrLines { .. }
        | IrInst::StrByte { .. }
        | IrInst::StrSlice { .. }
        | IrInst::ListSlice { .. }
        | IrInst::CloneVal { .. }
        | IrInst::Is { .. }
        | IrInst::FloatMathUnary { .. }
        | IrInst::FloatMathBinary { .. }
        | IrInst::Clamp { .. }
        | IrInst::IntUnary { .. }
        | IrInst::IntMath { .. }
        | IrInst::Format { .. }
        | IrInst::Drop { .. }
        | IrInst::DropPlace { .. }
        | IrInst::DropParts { .. } => false,
    }
}

/// The functions of the program that are called to show these parts.
pub fn strings_called(registry: &TypeRegistry, parts: &[IrFormatPart]) -> Vec<String> {
    let owners = parts.iter().filter_map(IrFormatPart::value).flat_map(|(_, ty)| registry.shown(ty));
    // The second version runs the same code.
    owners.map(|owner| format!("{owner}.{}", registry.own_string(&owner).unwrap_or_default())).collect()
}

/// Whether the function `name` can run in the middle of a line that is printed: it can't wait, prints nothing itself and
/// calls no C. It only has to be right if it says yes.
pub fn only_shows(module: &IrModule, registry: &TypeRegistry, name: &str) -> bool {
    let prints = |f: &IrFunction| {
        f.blocks.iter().flat_map(|block| &block.insts).any(|inst| matches!(inst, IrInst::Print { .. }))
    };
    let in_c = |name: &String| is_in_c(registry, name) || registry.c_functions.contains(name);
    let Some(f) = module.functions.iter().find(|f| f.name == name) else { return false };
    let is_calm = |names: HashSet<String>| {
        !names.iter().any(in_c) && !module.functions.iter().any(|f| names.contains(&f.name) && prints(f))
    };
    !prints(f) && reached(module, registry, f).is_some_and(is_calm)
}

/// Whether a task can wait while `f` runs: for a lock, a message, another task. It only has to be right if it says no.
fn can_wait(module: &IrModule, registry: &TypeRegistry, f: &IrFunction) -> bool {
    reached(module, registry, f).is_none_or(|names| names.iter().any(|name| is_in_c(registry, name)))
}

/// The functions that `f` can call, itself or through others. `None` if it isn't known what it calls.
fn reached(module: &IrModule, registry: &TypeRegistry, f: &IrFunction) -> Option<HashSet<String>> {
    let functions: HashMap<&str, &IrFunction> = module.functions.iter().map(|f| (&f.name[..], f)).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut open = vec![f];
    while let Some(f) = open.pop() {
        let calls = f.blocks.iter().flat_map(|block| &block.insts).filter_map(|inst| match inst {
            IrInst::Call { callee: IrCallee::Text(_), .. } => None,
            IrInst::Call { callee, .. } => Some(callee),
            _ => None,
        });
        if f.starts_task() || calls.into_iter().any(|callee| callee.function().is_none()) {
            return None;
        }
        let mut called: Vec<String> = names_in(f).map(str::to_string).collect();
        // Closing or showing a value can run a function of its type. Only the types tell where that is.
        for local in &f.locals {
            if registry.compares_by_function(&local.ty) {
                return None;
            }
            // What a pointer leads to can be closed as well, for example by `all.clear()`.
            let ty = local.ty.behind_pointers();
            called.extend(registry.closers(ty).iter().map(|owner| format!("{owner}.close")));
            if registry.owns_kept_closure(ty) {
                let kept = module.functions.iter().filter(|f| f.closure.as_ref().is_some_and(|closure| closure.owns));
                let taken = kept
                    .flat_map(|f| f.closure.iter().flat_map(|closure| &closure.captured).map(|id| &f.locals[*id].ty));
                called.extend(taken.flat_map(|ty| registry.closers(ty)).map(|owner| format!("{owner}.close")));
            }
            let shown = registry.shown(&local.ty);
            called.extend(
                shown.iter().map(|owner| format!("{owner}.{}", registry.own_string(owner).unwrap_or_default())),
            );
        }
        for name in called {
            if !seen.contains(&name) {
                open.extend(functions.get(&name[..]));
                seen.insert(name);
            }
        }
    }
    Some(seen)
}

impl<'a> Crashes<'a> {
    pub fn new(module: &'a IrModule, registry: &'a TypeRegistry, check_overflow: bool) -> Self {
        // Starting a task is C code as well, and what crashes in the task doesn't crash here.
        let functions = module.functions.iter().filter(|f| !is_in_c(registry, &f.name) && f.starts.is_none());
        // A mistake in a C function isn't a crash that anything could be done about.
        let in_c = registry.c_functions.iter().map(String::as_str);
        let calm = functions.map(|f| f.name.as_str()).chain(in_c).collect();
        let mut found = Self { registry, check_overflow, calm };
        // Every function is calm until something in it can crash, and then the ones that call it aren't either.
        let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut open = Vec::new();
        for f in module.functions.iter().filter(|f| found.calm.contains(f.name.as_str())) {
            for inst in f.blocks.iter().flat_map(|block| &block.insts) {
                match inst {
                    IrInst::Call { callee, .. } if callee.function().is_some_and(|name| found.calm.contains(name)) => {
                        callers.entry(callee.function().unwrap()).or_default().push(&f.name);
                    }
                    IrInst::AddFormat { parts, .. } => {
                        for name in strings_called(registry, parts) {
                            match found.calm.get(name.as_str()) {
                                Some(&name) => callers.entry(name).or_default().push(f.name.as_str()),
                                None => open.push(f.name.as_str()),
                            }
                        }
                    }
                    inst if found.can_crash(f, inst) => open.push(f.name.as_str()),
                    _ => {}
                }
            }
        }
        while let Some(name) = open.pop() {
            if found.calm.remove(name) {
                open.extend(callers.remove(name).into_iter().flatten());
            }
        }
        found
    }

    /// Whether a function of the program that shows one of these parts can crash.
    fn can_crash_in_parts(&self, parts: &[IrFormatPart]) -> bool {
        strings_called(self.registry, parts).iter().any(|name| !self.calm.contains(name.as_str()))
    }

    /// The values in `f` that are there while something can crash.
    pub fn guards(&self, f: &IrFunction) -> Vec<Guard> {
        let mut owners: Vec<Option<Guard>> = f.locals.iter().map(|_| None).collect();
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            match inst {
                IrInst::Drop { local, flag: Some(flag) } => {
                    owners[*flag] = Some(Guard { local: *local, flag: *flag, parts: None });
                }
                IrInst::DropParts { flag: Some(flag), parts } => {
                    let Some(local) = parts.iter().find_map(|part| part.place.path_in_local()) else { continue };
                    owners[*flag] = Some(Guard { local: local.0, flag: *flag, parts: Some(parts.clone()) });
                }
                _ => {}
            }
        }
        if owners.iter().all(Option::is_none) {
            return Vec::new();
        }
        // The flags that can be on at the start of each block.
        let mut at_start: Vec<Option<HashSet<LocalId>>> = f.blocks.iter().map(|_| None).collect();
        let mut needed = HashSet::new();
        at_start[0] = Some(HashSet::new());
        let mut open: Vec<BlockId> = vec![0];
        while let Some(id) = open.pop() {
            let mut on = at_start[id].clone().unwrap_or_default();
            for inst in &f.blocks[id].insts {
                match inst {
                    IrInst::SetFlag { flag, active: true } if owners[*flag].is_some() => {
                        on.insert(*flag);
                    }
                    IrInst::SetFlag { flag, active: false }
                    | IrInst::Drop { flag: Some(flag), .. }
                    | IrInst::DropParts { flag: Some(flag), .. } => {
                        on.remove(flag);
                    }
                    inst if self.can_crash(f, inst) => needed.extend(on.iter().copied()),
                    _ => {}
                }
            }
            for next in targets(&f.blocks[id].term) {
                let grows = match &mut at_start[next] {
                    Some(known) => {
                        let before = known.len();
                        known.extend(on.iter().copied());
                        known.len() > before
                    }
                    slot => {
                        *slot = Some(on.clone());
                        true
                    }
                };
                if grows {
                    open.push(next);
                }
            }
        }
        owners.into_iter().flatten().filter(|guard| needed.contains(&guard.flag)).collect()
    }

    /// True if something in one of these blocks can crash.
    pub fn can_crash_in(&self, f: &IrFunction, blocks: &[BlockId]) -> bool {
        blocks.iter().flat_map(|id| &f.blocks[*id].insts).any(|inst| self.can_crash(f, inst))
    }

    /// True if `inst` can crash. Closing a value can't: if a `close` that runs by itself crashes, the
    /// whole program ends. The same is true if there is no memory left.
    pub fn can_crash(&self, f: &IrFunction, inst: &IrInst) -> bool {
        let ty = |local: &LocalId| &f.locals[*local].ty;
        let own_equals = |ty: &Type| self.registry.compares_by_function(ty);
        let own_key = |ty: &Type| !self.registry.by_key(ty).is_empty();
        match inst {
            IrInst::Call { callee: IrCallee::Text(_), .. } => false,
            IrInst::Call { callee, .. } => callee.function().is_none_or(|name| !self.calm.contains(name)),
            IrInst::AssertFail { .. }
            | IrInst::NullFail { .. }
            | IrInst::Clamp { .. }
            | IrInst::ListSwap { .. }
            | IrInst::ArraySwap { .. }
            | IrInst::Reserve { .. }
            | IrInst::StrSlice { checked_opt: false, .. }
            | IrInst::PartOf { index: Some(_), .. }
            | IrInst::ListSlice { checked_opt: false, .. } => true,
            IrInst::Unary { op, val, .. } => self.check_overflow && *op == UnaryOp::Neg && matches!(ty(val), Type::Int(_)),
            IrInst::Binary { op, left, .. } => match op {
                BinaryOp::Div | BinaryOp::Rem => matches!(ty(left), Type::Int(_)),
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Shl | BinaryOp::Shr => {
                    self.check_overflow && matches!(ty(left), Type::Int(_))
                }
                BinaryOp::Eq | BinaryOp::NotEq => own_equals(ty(left)),
                _ => false,
            },
            IrInst::ListTotal { op, elem_ty, .. } => *op == TotalOp::Sum && self.check_overflow && matches!(elem_ty, Type::Int(_)),
            IrInst::EqBehind { ty, .. } => own_equals(ty),
            // If the disk is full, for example.
            IrInst::Print { .. } | IrInst::AddFormat { printed: Printed::Yes | Printed::If(_), .. } => true,
            IrInst::AddFormat { parts, .. } => self.can_crash_in_parts(parts),
            IrInst::ListContains { elem_ty, .. } | IrInst::ArrayContains { elem_ty, .. } => own_equals(elem_ty),
            IrInst::ListChange { op, list, .. } => matches!(op, ListOp::Insert | ListOp::RemoveRange) || is_checked(list),
            IrInst::ReadNumber { data, bounds_elided, .. } | IrInst::WriteNumber { data, bounds_elided, .. } => {
                !bounds_elided || is_checked(data)
            }
            IrInst::AddrOf { place, .. }
            | IrInst::LoadPlace { place, .. }
            | IrInst::StorePlace { place, .. }
            | IrInst::UnwrapSomeRef { place, .. }
            | IrInst::TakeOptional { place, .. }
            | IrInst::DropPlace { place, .. }
            | IrInst::ListPush { list: place, .. }
            | IrInst::ListPop { list: place, .. } => is_checked(place),
            IrInst::MapSet { map, key_ty, .. }
            | IrInst::MapGetOrInsert { map, key_ty, .. }
            | IrInst::MapRemove { map, key_ty, .. } => is_checked(map) || own_key(key_ty),
            IrInst::MapGet { key_ty, .. } | IrInst::MapContains { key_ty, .. } => own_key(key_ty),
            IrInst::Const { .. }
            | IrInst::CopyLocal { .. }
            | IrInst::SetFlag { .. }
            | IrInst::SamePlace { .. }
            | IrInst::Cast { .. }
            | IrInst::MakeStruct { .. }
            | IrInst::MakeEnum { .. }
            | IrInst::EnumTag { .. }
            | IrInst::EnumField { .. }
            | IrInst::MakeSome { .. }
            | IrInst::MakeNone { .. }
            | IrInst::IsSome { .. }
            | IrInst::UnwrapSome { .. }
            | IrInst::MakeOk { .. }
            | IrInst::MakeErr { .. }
            | IrInst::IsOk { .. }
            | IrInst::UnwrapOk { .. }
            | IrInst::UnwrapErr { .. }
            | IrInst::ListNew { .. }
            | IrInst::MakeClosure { .. }
            | IrInst::KeepClosure { .. }
            | IrInst::ListConst { .. }
            | IrInst::ListInit { .. }
            | IrInst::ListLen { .. }
            | IrInst::ListGet { .. }
            | IrInst::ListEnd { .. }
            | IrInst::ListJoin { .. }
            | IrInst::ArrayInit { .. }
            | IrInst::ArrayConst { .. }
            | IrInst::ArrayRepeat { .. }
            | IrInst::ArrayGet { .. }
            | IrInst::MapNew { .. }
            | IrInst::MapLen { .. }
            | IrInst::MapNext { .. }
            | IrInst::MapEntry { .. }
            | IrInst::TextNext { .. }
            | IrInst::LinesNext { .. }
            | IrInst::SplitNext { .. }
            | IrInst::PartOf { index: None, .. }
            | IrInst::StrFromView { .. }
            | IrInst::StrAsView { .. }
            | IrInst::ViewAsStr { .. }
            | IrInst::StrLen { .. }
            | IrInst::StrTrim { .. }
            | IrInst::StrLines { .. }
            | IrInst::StrByte { .. }
            | IrInst::StrSlice { .. }
            | IrInst::ListSlice { .. }
            | IrInst::ReadFile { .. }
            | IrInst::CloneVal { .. }
            | IrInst::Is { .. }
            | IrInst::FloatMathUnary { .. }
            | IrInst::FloatMathBinary { .. }
            | IrInst::IntUnary { .. }
            | IrInst::IntMath { .. }
            | IrInst::Format { .. }
            | IrInst::Drop { .. }
            | IrInst::DropParts { .. } => false,
        }
    }
}

/// True if finding `place` runs a check that can fail.
fn is_checked(place: &IrPlace) -> bool {
    match place {
        IrPlace::Local(_) | IrPlace::Const(_) | IrPlace::Deref(_) => false,
        IrPlace::Field { base, .. } => is_checked(base),
        IrPlace::Index { base, bounds_elided, .. } => !bounds_elided || is_checked(base),
    }
}

pub fn targets(term: &IrTerm) -> Vec<BlockId> {
    match term {
        IrTerm::Jump(next) => vec![*next],
        IrTerm::Branch { then_bb, else_bb, .. } | IrTerm::BranchLikely { then_bb, else_bb, .. } => vec![*then_bb, *else_bb],
        IrTerm::SwitchTag { cases, default_bb, .. } => cases.iter().map(|(_, bb)| *bb).chain([*default_bb]).collect(),
        IrTerm::Return(_) | IrTerm::Unreachable => Vec::new(),
    }
}
