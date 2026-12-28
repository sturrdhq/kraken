//! Answers about types that were worked out before.
//!
//! What a call can store is asked for every pair of borrows that it leads to. In a function with many
//! borrows those are millions of questions, but only about a few different types.

use super::*;

/// A type, as its place in `TypeAnswers::types`.
type TypeNumber = usize;

/// The pointers kept in some data, one for each type.
type Leaves = Rc<[Leaf]>;

/// A checker for one function has its own answers, because the types can't change while a function is
/// checked.
#[derive(Default)]
pub(super) struct TypeAnswers {
    types: RefCell<Vec<Type>>,
    numbers: RefCell<HashMap<Type, TypeNumber>>,
    points_into: Pairs,
    leads_into: Pairs,
    leads_beyond: Pairs,
    can_split: Pairs,
    leaves: RefCell<HashMap<TypeNumber, Leaves>>,
    leaves_reached: RefCell<HashMap<(TypeNumber, TypeNumber), Option<Leaves>>>,
}

/// The answers to one question about two types.
#[derive(Default)]
struct Pairs(RefCell<Vec<Vec<Option<bool>>>>);

impl Pairs {
    fn get(&self, a: TypeNumber, b: TypeNumber, work_out: impl FnOnce() -> bool) -> bool {
        if let Some(Some(known)) = self.0.borrow().get(a).and_then(|row| row.get(b)) {
            return *known;
        }
        let answer = work_out();
        let mut rows = self.0.borrow_mut();
        let len = rows.len().max(a + 1);
        rows.resize_with(len, Vec::new);
        let len = rows[a].len().max(b + 1);
        rows[a].resize(len, None);
        rows[a][b] = Some(answer);
        answer
    }
}

/// A pointer kept somewhere in a value.
#[derive(Clone, Copy)]
pub(super) struct Leaf {
    ty: TypeNumber,
    pub(super) is_shared: bool,
}

/// The types of the data at a borrow, in the order they are asked for.
pub(super) struct BorrowTypes {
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
        types.push(ty.clone());
        self.answers.numbers.borrow_mut().insert(ty.clone(), types.len() - 1);
        types.len() - 1
    }

    fn type_numbered(&self, number: TypeNumber) -> Type {
        self.answers.types.borrow()[number].clone()
    }

    fn numbered_points_into(&self, holder: TypeNumber, owner: TypeNumber) -> bool {
        let work_out = || self.registry.points_into(&self.type_numbered(holder), &self.type_numbered(owner));
        self.answers.points_into.get(holder, owner, work_out)
    }

    fn numbered_leads_into(&self, holder: TypeNumber, owner: TypeNumber) -> bool {
        let work_out = || self.registry.leads_into(&self.type_numbered(holder), &self.type_numbered(owner));
        self.answers.leads_into.get(holder, owner, work_out)
    }

    /// See `TypeRegistry::points_into`.
    pub(super) fn points_into(&self, holder: &Type, owner: &Type) -> bool {
        self.numbered_points_into(self.number_of(holder), self.number_of(owner))
    }

    /// See `TypeRegistry::leads_into`.
    pub(super) fn leads_into(&self, holder: &Type, owner: &Type) -> bool {
        self.numbered_leads_into(self.number_of(holder), self.number_of(owner))
    }

    /// True if two pointers kept in a value of type `holder` can go to separate parts of `whole`, and one
    /// could be stored behind the other. See `TypeRegistry::can_split`.
    pub(super) fn can_split(&self, whole: &Type, holder: &Type) -> bool {
        let work_out = || self.registry.can_split(whole, &self.registry.pointer_leaves(holder));
        self.answers.can_split.get(self.number_of(whole), self.number_of(holder), work_out)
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
        let number = self.number_of(ty);
        if let Some(known) = self.answers.leaves.borrow().get(&number) {
            return known.clone();
        }
        let leaves = self.leaves_in(std::slice::from_ref(ty));
        self.answers.leaves.borrow_mut().insert(number, leaves.clone());
        leaves
    }

    /// The pointers kept in the parts of `data` that a value of type `param` leads to, one for each type.
    /// `None` if a type isn't known.
    pub(super) fn leaves_reached(&self, param: &Type, data: &Type) -> Option<Leaves> {
        let numbers = (self.number_of(param), self.number_of(data));
        if let Some(known) = self.answers.leaves_reached.borrow().get(&numbers) {
            return known.clone();
        }
        let parts = self.registry.parts_reached(param, data, false);
        let leaves = parts.map(|parts| self.leaves_in(&parts));
        self.answers.leaves_reached.borrow_mut().insert(numbers, leaves.clone());
        leaves
    }

    /// The types that `could_hold` and `could_go_through` look at, for `fits` and `goes_through`.
    pub(super) fn borrow_types(&self, b: &BorrowEntry) -> BorrowTypes {
        let at_borrow = self.types_at_borrow(b);
        let mut owners = Vec::new();
        for ty in &at_borrow {
            self.add_with_pointees(ty, &mut owners);
        }
        let data = if self.stand_in_param(b.target).is_some() {
            at_borrow.iter().map(|ty| self.number_of(ty)).collect()
        } else {
            let mut data = Vec::new();
            let field = self.locked_field(b);
            self.add_with_pointees(field.as_ref().unwrap_or_else(|| self.ty_of_target(b)), &mut data);
            data
        };
        BorrowTypes { data, owners }
    }

    fn add_with_pointees(&self, mut ty: &Type, out: &mut Vec<TypeNumber>) {
        out.push(self.number_of(ty));
        while let Type::Ref { inner, .. } = ty {
            ty = inner;
            out.push(self.number_of(ty));
        }
    }

    /// `could_hold` for one pointer.
    pub(super) fn fits(&self, leaf: Leaf, types: &BorrowTypes) -> bool {
        types.data.iter().any(|ty| self.numbered_points_into(leaf.ty, *ty))
    }

    /// `could_go_through` for one pointer.
    pub(super) fn goes_through(&self, leaf: Leaf, types: &BorrowTypes) -> bool {
        types.owners.iter().any(|ty| self.numbered_leads_into(leaf.ty, *ty))
    }

    /// True if this pointer could point at something behind a `&mut` in that data, and not only at the data itself.
    pub(super) fn goes_beyond(&self, leaf: Leaf, types: &BorrowTypes) -> bool {
        let leads_beyond = |ty: TypeNumber| {
            let work_out = || self.registry.leads_beyond(&self.type_numbered(leaf.ty), &self.type_numbered(ty));
            self.answers.leads_beyond.get(leaf.ty, ty, work_out)
        };
        types.owners.iter().any(|ty| leads_beyond(*ty))
    }
}
