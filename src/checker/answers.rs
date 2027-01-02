//! Answers about types that were worked out before.
//!
//! What a call can store is asked for every pair of borrows that it leads to. In a function with many
//! borrows those are millions of questions, but only about a few different types.

use std::hash::{BuildHasherDefault, Hash, Hasher};

use super::*;

/// A type, as its place in `TypeAnswers::types`.
type TypeNumber = u32;

/// The pointers kept in some data, one for each type.
type Leaves = Rc<[Leaf]>;

type Map<K, V> = HashMap<K, V, BuildHasherDefault<QuickHasher>>;

/// The answers to one question.
type Answers<K, V> = RefCell<Map<K, V>>;

/// The answers for each path in data of a type.
type ByPath<K, V> = Answers<K, Map<Vec<String>, V>>;

/// The answers to one question about two types.
type Pairs = Answers<(TypeNumber, TypeNumber), bool>;

/// What was found out about the types of a program. The types can't change while a function is checked. If they are still
/// the same for the next one, that one gets the answers too. See `for_types_in`.
#[derive(Default)]
pub(super) struct TypeAnswers {
    /// What they were worked out with. See `TypeRegistry::versions_of_types`.
    versions: [u64; 4],
    types: RefCell<Vec<Type>>,
    numbers: Answers<Type, TypeNumber>,
    points_into: Pairs,
    leads_into: Pairs,
    leads_beyond: Pairs,
    can_split: Pairs,
    can_borrow_from: Pairs,
    can_store_from: Pairs,
    /// For structs and enums, by name.
    contains_borrow: Answers<String, bool>,
    keeps_several: Answers<TypeNumber, bool>,
    keeps_each_mut: Answers<TypeNumber, bool>,
    leads_to_mut: Answers<TypeNumber, bool>,
    /// By the holder, the data and the sources.
    view_of: Answers<Vec<TypeNumber>, bool>,
    view_beside: Answers<Vec<TypeNumber>, bool>,
    /// By the parameter, the type of what the function gives, and the parameter that it stores that in.
    takes_all_out: ByPath<(TypeNumber, TypeNumber, Option<TypeNumber>), bool>,
    pointees: Answers<TypeNumber, Rc<[(bool, Type)]>>,
    stores: Answers<TypeNumber, Rc<[Type]>>,
    types_at: ByPath<TypeNumber, Rc<[Type]>>,
    data_at: ByPath<(TypeNumber, Way), Rc<DataAt>>,
    leaves: Answers<TypeNumber, Leaves>,
    leaves_reached: Answers<(TypeNumber, TypeNumber), Option<Leaves>>,
}

impl TypeAnswers {
    /// These answers for the next function that is checked, or none if a type has been added or changed.
    pub(super) fn for_types_in(self, registry: &TypeRegistry) -> Self {
        let versions = registry.versions_of_types();
        if self.versions == versions {
            return self;
        }
        Self { versions, ..Self::default() }
    }
}

/// Works out the answer for `key` if it isn't known.
fn once<K: Hash + Eq, V: Clone>(answers: &Answers<K, V>, key: K, work_out: impl FnOnce() -> V) -> V {
    if let Some(known) = answers.borrow().get(&key) {
        return known.clone();
    }
    let answer = work_out();
    answers.borrow_mut().insert(key, answer.clone());
    answer
}

/// The same for the data at `path`.
fn once_at<K: Hash + Eq, V: Clone>(answers: &ByPath<K, V>, key: K, path: &[String], work_out: impl FnOnce() -> V) -> V {
    if let Some(known) = answers.borrow().get(&key).and_then(|paths| paths.get(path)) {
        return known.clone();
    }
    let answer = work_out();
    answers.borrow_mut().entry(key).or_default().insert(path.to_vec(), answer.clone());
    answer
}

/// A pointer kept somewhere in a value.
#[derive(Clone, Copy)]
pub(super) struct Leaf {
    ty: TypeNumber,
    pub(super) is_shared: bool,
}

/// How a borrow leads to its data.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Way {
    /// Through a parameter of this type.
    Param,
    /// It is a lock on a field of a variable of this type.
    Lock,
    /// It points at a variable of this type, or into it.
    Variable,
}

/// The data at a borrow.
pub(super) struct DataAt {
    pub(super) types: Rc<[Type]>,
    /// What a pointer to this data can point at.
    data: Vec<TypeNumber>,
    /// What it goes through if it points at something behind a `&mut` in the data.
    owners: Vec<TypeNumber>,
}

impl FnChecker<'_> {
    fn number_of(&self, ty: &Type) -> TypeNumber {
        if let Some(known) = self.answers.numbers.borrow().get(ty) {
            return *known;
        }
        let mut types = self.answers.types.borrow_mut();
        let number = TypeNumber::try_from(types.len()).expect("a program has fewer types than this");
        types.push(ty.clone());
        self.answers.numbers.borrow_mut().insert(ty.clone(), number);
        number
    }

    fn type_numbered(&self, number: TypeNumber) -> Type {
        self.answers.types.borrow()[number as usize].clone()
    }

    fn numbered_points_into(&self, holder: TypeNumber, owner: TypeNumber) -> bool {
        let work_out = || self.registry.points_into(&self.type_numbered(holder), &self.type_numbered(owner));
        once(&self.answers.points_into, (holder, owner), work_out)
    }

    fn numbered_leads_into(&self, holder: TypeNumber, owner: TypeNumber) -> bool {
        let work_out = || self.registry.leads_into(&self.type_numbered(holder), &self.type_numbered(owner));
        once(&self.answers.leads_into, (holder, owner), work_out)
    }

    fn numbered_leads_beyond(&self, holder: TypeNumber, owner: TypeNumber) -> bool {
        let work_out = || self.registry.leads_beyond(&self.type_numbered(holder), &self.type_numbered(owner));
        once(&self.answers.leads_beyond, (holder, owner), work_out)
    }

    /// See `TypeRegistry::points_into`.
    pub(super) fn points_into(&self, holder: &Type, owner: &Type) -> bool {
        self.numbered_points_into(self.number_of(holder), self.number_of(owner))
    }

    /// See `TypeRegistry::leads_beyond`.
    pub(super) fn leads_beyond(&self, holder: &Type, owner: &Type) -> bool {
        self.numbered_leads_beyond(self.number_of(holder), self.number_of(owner))
    }

    /// See `TypeRegistry::output_can_borrow_from`.
    pub(super) fn output_can_borrow_from(&self, output: &Type, input: &Type) -> bool {
        let work_out = || self.registry.output_can_borrow_from(output, input);
        once(&self.answers.can_borrow_from, (self.number_of(output), self.number_of(input)), work_out)
    }

    /// True if a function that gets a `param` could change a pointer in data of type `data` that it leads to, or if a type
    /// isn't known.
    pub(super) fn can_store_from(&self, param: &Type, data: &Type) -> bool {
        let work_out = || {
            let parts = self.registry.parts_reached(param, data, true);
            parts.is_none_or(|parts| parts.iter().any(|part| self.contains_borrow(part)))
        };
        once(&self.answers.can_store_from, (self.number_of(param), self.number_of(data)), work_out)
    }

    /// True if a function that gets a `param` could store a pointer in the data at `to`, going by the types. An entry can also
    /// stand for the data that a pointer there leads to, so that counts too.
    pub(super) fn can_store_at(&self, param: &Type, to: &BorrowEntry) -> bool {
        let at = self.data_at(to);
        at.types.iter().any(|ty| self.can_store_from(param, ty))
            || at.data.iter().any(|ty| self.can_store_from(param, &self.type_numbered(*ty)))
    }

    /// True if two pointers kept in a value of type `holder` can go to separate parts of `whole`, and one
    /// could be stored behind the other. See `TypeRegistry::can_split`.
    pub(super) fn can_split(&self, whole: &Type, holder: &Type) -> bool {
        let work_out = || self.registry.can_split(whole, &self.registry.pointer_leaves(holder));
        once(&self.answers.can_split, (self.number_of(whole), self.number_of(holder)), work_out)
    }

    /// See `TypeRegistry::contains_borrow`.
    pub(super) fn contains_borrow(&self, ty: &Type) -> bool {
        match ty {
            Type::Struct(name) | Type::Enum(name) => {
                if let Some(known) = self.answers.contains_borrow.borrow().get(name) {
                    return *known;
                }
                let answer = self.registry.contains_borrow(ty);
                self.answers.contains_borrow.borrow_mut().insert(name.clone(), answer);
                answer
            }
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => self.contains_borrow(inner),
            Type::Map(a, b) | Type::Fallible { ok: a, err: b } => self.contains_borrow(a) || self.contains_borrow(b),
            _ => self.registry.contains_borrow(ty),
        }
    }

    /// See `TypeRegistry::keeps_several_pointers`.
    pub(super) fn keeps_several_pointers(&self, ty: &Type) -> bool {
        once(&self.answers.keeps_several, self.number_of(ty), || self.registry.keeps_several_pointers(ty))
    }

    /// See `TypeRegistry::keeps_each_mut`.
    pub(super) fn keeps_each_mut(&self, data: &Type) -> bool {
        once(&self.answers.keeps_each_mut, self.number_of(data), || self.registry.keeps_each_mut(data))
    }

    /// See `TypeRegistry::leads_to_mut`.
    pub(super) fn leads_to_mut(&self, ty: &Type) -> bool {
        once(&self.answers.leads_to_mut, self.number_of(ty), || self.registry.leads_to_mut(ty))
    }

    fn numbers_of(&self, holder: &Type, whole: &Type, sources: &[Type]) -> Vec<TypeNumber> {
        [holder, whole].into_iter().chain(sources).map(|ty| self.number_of(ty)).collect()
    }

    /// See `TypeRegistry::view_of`.
    pub(super) fn view_of(&self, holder: &Type, whole: &Type, sources: &[Type]) -> bool {
        let work_out = || self.registry.view_of(holder, whole, sources);
        once(&self.answers.view_of, self.numbers_of(holder, whole, sources), work_out)
    }

    /// See `TypeRegistry::view_beside`.
    pub(super) fn view_beside(&self, holder: &Type, whole: &Type, sources: &[Type]) -> bool {
        let work_out = || self.registry.view_beside(holder, whole, sources);
        once(&self.answers.view_beside, self.numbers_of(holder, whole, sources), work_out)
    }

    /// See `TypeRegistry::is_taken_out`.
    pub(super) fn is_taken_out(&self, sig: &FnSig, what: Gives, source: &FromSource) -> bool {
        self.registry.is_taken_out_or(sig, what, source, || {
            let work_out = || self.registry.takes_all_out(sig, what, source);
            // Two functions can have the same name, but this only depends on these types.
            let Some(given) = sig.type_of(what) else { return work_out() };
            let number = |param: usize| self.number_of(&sig.params[param].1);
            let stored_in = if let Gives::Stored(param) = what { Some(number(param)) } else { None };
            let key = (number(source.param), self.number_of(given), stored_in);
            once_at(&self.answers.takes_all_out, key, &source.fields, work_out)
        })
    }

    /// See `TypeRegistry::direct_pointees`.
    pub(super) fn direct_pointees(&self, ty: &Type) -> Rc<[(bool, Type)]> {
        once(&self.answers.pointees, self.number_of(ty), || self.registry.direct_pointees(ty).into())
    }

    /// See `TypeRegistry::stores_in`.
    pub(super) fn stores_in(&self, ty: &Type) -> Rc<[Type]> {
        once(&self.answers.stores, self.number_of(ty), || self.registry.stores_in(ty).into())
    }

    /// See `TypeRegistry::types_at`.
    pub(super) fn types_at(&self, param: &Type, path: &[String]) -> Rc<[Type]> {
        let work_out = || self.registry.types_at(param, path).into();
        once_at(&self.answers.types_at, self.number_of(param), path, work_out)
    }

    fn leaves_in(&self, parts: &[Type]) -> Leaves {
        let mut leaves: Vec<Leaf> = Vec::new();
        for leaf in parts.iter().flat_map(|part| self.registry.pointer_leaves(part)) {
            let ty = self.number_of(&leaf);
            if !leaves.iter().any(|known| known.ty == ty) {
                let is_shared = matches!(leaf, Type::StrView | Type::Ref { mutable: false, .. });
                leaves.push(Leaf { ty, is_shared });
            }
        }
        leaves.into()
    }

    /// The pointers kept in a value of type `ty`, one for each type.
    pub(super) fn leaves_of(&self, ty: &Type) -> Leaves {
        once(&self.answers.leaves, self.number_of(ty), || self.leaves_in(std::slice::from_ref(ty)))
    }

    /// The pointers kept in the parts of `data` that a value of type `param` leads to, one for each type.
    /// `None` if a type isn't known.
    pub(super) fn leaves_reached(&self, param: &Type, data: &Type) -> Option<Leaves> {
        let work_out = || self.registry.parts_reached(param, data, false).map(|parts| self.leaves_in(&parts));
        once(&self.answers.leaves_reached, (self.number_of(param), self.number_of(data)), work_out)
    }

    /// What `could_hold`, `could_go_through` and `types_at_borrow` look at.
    pub(super) fn data_at(&self, b: &BorrowEntry) -> Rc<DataAt> {
        let (whole, way) = match self.stand_in_param(b.target) {
            Some(param) => (self.param_ty(param), Way::Param),
            None if !b.fields.is_empty() && b.is_way_to_other_data() => (self.ty_of_target(b), Way::Lock),
            None => (self.ty_of_target(b), Way::Variable),
        };
        let work_out = || Rc::new(self.find_data_at(whole, way, &b.fields));
        once_at(&self.answers.data_at, (self.number_of(whole), way), &b.fields, work_out)
    }

    fn find_data_at(&self, whole: &Type, way: Way, path: &[String]) -> DataAt {
        let field = (way == Way::Lock).then(|| self.known_type_at(whole, path)).flatten();
        let types: Rc<[Type]> = match way {
            // Any type can be further in, and `Unknown` fits everything.
            Way::Param if hops(path) >= MAX_HOPS => [Type::Unknown].into(),
            Way::Param => self.types_at(whole, path),
            Way::Lock | Way::Variable => match &field {
                Some(field) => [field.clone()].into(),
                None => {
                    let mut found = self.types_at(whole, path).to_vec();
                    if matches!(whole, Type::Ref { .. } | Type::StrView) || found.contains(&Type::Unknown) {
                        found.push(whole.clone());
                    }
                    found.into()
                }
            },
        };
        let mut owners = Vec::new();
        types.iter().for_each(|ty| self.add_with_pointees(ty, &mut owners));
        let mut data = Vec::new();
        match way {
            Way::Param => data.extend(types.iter().map(|ty| self.number_of(ty))),
            // It can also stand for the data behind this variable, if that is a pointer.
            Way::Lock | Way::Variable => self.add_with_pointees(field.as_ref().unwrap_or(whole), &mut data),
        }
        DataAt { types, data, owners }
    }

    fn add_with_pointees(&self, mut ty: &Type, out: &mut Vec<TypeNumber>) {
        out.push(self.number_of(ty));
        while let Type::Ref { inner, .. } = ty {
            ty = inner;
            out.push(self.number_of(ty));
        }
    }

    /// The types of the data at a borrow.
    pub(super) fn types_at_borrow(&self, b: &BorrowEntry) -> Rc<[Type]> {
        Rc::clone(&self.data_at(b).types)
    }

    /// True if a pointer kept in a `holder` could point at something behind a `&mut` in the data that `b`
    /// describes.
    pub(super) fn could_go_through(&self, holder: &Type, b: &BorrowEntry) -> bool {
        let holder = self.number_of(holder);
        self.data_at(b).owners.iter().any(|ty| self.numbered_leads_into(holder, *ty))
    }

    /// True if a pointer kept in a `holder` could point at the data that `b` describes.
    pub(super) fn could_hold(&self, holder: &Type, b: &BorrowEntry) -> bool {
        let holder = self.number_of(holder);
        self.data_at(b).data.iter().any(|ty| self.numbered_points_into(holder, *ty))
    }

    /// `could_hold` for one pointer.
    pub(super) fn fits(&self, leaf: Leaf, at: &DataAt) -> bool {
        at.data.iter().any(|ty| self.numbered_points_into(leaf.ty, *ty))
    }

    /// `could_go_through` for one pointer.
    pub(super) fn goes_through(&self, leaf: Leaf, at: &DataAt) -> bool {
        at.owners.iter().any(|ty| self.numbered_leads_into(leaf.ty, *ty))
    }

    /// True if this pointer could point at something behind a `&mut` in that data, and not only at the data itself.
    pub(super) fn goes_beyond(&self, leaf: Leaf, at: &DataAt) -> bool {
        at.owners.iter().any(|ty| self.numbered_leads_beyond(leaf.ty, *ty))
    }
}

/// Finds the place of a key in a table with a few steps. The hash of the standard library takes much longer, because nobody
/// can choose keys that all get the same place there. Whoever writes a program can only make their own check slower.
#[derive(Default)]
struct QuickHasher(u64);

impl QuickHasher {
    fn add(&mut self, part: u64) {
        let product = u128::from(self.0 ^ part ^ 0x9E37_79B9_7F4A_7C15) * u128::from(0xD6E8_FEB8_6659_FD93_u64);
        self.0 = (product >> 64) as u64 ^ product as u64;
    }
}

impl Hasher for QuickHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (parts, rest) = bytes.as_chunks::<8>();
        parts.iter().for_each(|part| self.add(u64::from_le_bytes(*part)));
        if !rest.is_empty() {
            self.add(rest.iter().fold(rest.len() as u64, |part, byte| part << 8 | u64::from(*byte)));
        }
    }

    fn write_u8(&mut self, part: u8) {
        self.add(part.into());
    }

    fn write_u32(&mut self, part: u32) {
        self.add(part.into());
    }

    fn write_u64(&mut self, part: u64) {
        self.add(part);
    }

    fn write_usize(&mut self, part: usize) {
        self.add(part as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}
