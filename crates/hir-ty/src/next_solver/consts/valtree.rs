use std::hash::Hash;

use intern::{Interned, InternedRef, impl_internable};
use macros::{GenericTypeVisitable, TypeFoldable, TypeVisitable};
use rustc_abi::TargetDataLayout;
use rustc_type_ir::{GenericTypeVisitable, TypeFoldable, TypeVisitable, inherent::IntoKind};

use crate::{
    ParamEnvAndCrate,
    db::HirDatabase,
    next_solver::{ScalarInt, TyKind, WorldExposer, impl_stored_interned},
};

use super::{DbInterner, Ty};

pub type ValTreeKind<'db> = rustc_type_ir::ValTreeKind<DbInterner<'db>>;

/// A type-level constant value.
///
/// Represents a typed, fully evaluated constant.
#[derive(
    Debug, Copy, Clone, Eq, PartialEq, Hash, TypeFoldable, TypeVisitable, GenericTypeVisitable,
)]
pub struct ValueConst<'db> {
    pub ty: Ty<'db>,
    pub value: ValTree<'db>,
}

impl<'db> ValueConst<'db> {
    pub fn new(ty: Ty<'db>, kind: ValTreeKind<'db>) -> Self {
        let value = ValTree::new(kind);
        ValueConst { ty, value }
    }

    /// Attempts to convert to a `ValTreeKind::Leaf` value.
    pub fn try_to_leaf(self) -> Option<ScalarInt> {
        match self.value.inner() {
            ValTreeKind::Leaf(s) => Some(*s),
            ValTreeKind::Branch(_) => None,
        }
    }

    /// Attempts to extract the raw bits from the constant.
    ///
    /// Fails if the value can't be represented as bits (e.g. because it is a reference
    /// or an aggregate).
    #[inline]
    pub fn try_to_bits(
        self,
        db: &'db dyn HirDatabase,
        param_env: ParamEnvAndCrate<'db>,
    ) -> Option<u128> {
        let (TyKind::Bool | TyKind::Char | TyKind::Uint(_) | TyKind::Int(_) | TyKind::Float(_)) =
            self.ty.kind()
        else {
            return None;
        };
        let scalar = self.try_to_leaf()?;
        let size = db.layout_of_ty(self.ty.store(), param_env.store()).ok()?.size;
        Some(scalar.to_bits(size))
    }

    pub fn try_to_target_usize(self, data_layout: &TargetDataLayout) -> Option<u64> {
        if !self.ty.is_usize() {
            return None;
        }
        self.try_to_leaf().map(|s| s.to_target_usize(data_layout))
    }
}

impl<'db> rustc_type_ir::inherent::ValueConst<DbInterner<'db>> for ValueConst<'db> {
    fn ty(self) -> Ty<'db> {
        self.ty
    }

    fn valtree(self) -> ValTree<'db> {
        self.value
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValTree<'db> {
    interned: InternedRef<'db, ValTreeInterned>,
}

// SAFETY: manual impl is required in order to handle interned type
unsafe impl<'db, V: WorldExposer> GenericTypeVisitable<V> for ValTree<'db> {
    fn generic_visit_with(&self, visitor: &mut V) {
        if visitor.on_interned(self.interned).is_continue() {
            self.inner().generic_visit_with(visitor);
        }
    }
}

impl<'db> TypeVisitable<DbInterner<'db>> for ValTree<'db> {
    fn visit_with<V: rustc_type_ir::TypeVisitor<DbInterner<'db>>>(
        &self,
        visitor: &mut V,
    ) -> V::Result {
        self.inner().visit_with(visitor)
    }
}

impl<'db> TypeFoldable<DbInterner<'db>> for ValTree<'db> {
    fn try_fold_with<F: rustc_type_ir::FallibleTypeFolder<DbInterner<'db>>>(
        self,
        folder: &mut F,
    ) -> Result<Self, F::Error> {
        self.inner().try_fold_with(folder).map(ValTree::new)
    }

    fn fold_with<F: rustc_type_ir::TypeFolder<DbInterner<'db>>>(self, folder: &mut F) -> Self {
        ValTree::new(self.inner().fold_with(folder))
    }
}

#[derive(Debug, PartialEq, Eq, Hash, GenericTypeVisitable)]
pub(in super::super) struct ValTreeInterned(ValTreeKind<'static>);

impl_internable!(gc; ValTreeInterned);
impl_stored_interned!(ValTreeInterned, ValTree, StoredValTree);

const _: () = {
    const fn is_copy<T: Copy>() {}
    is_copy::<ValTree<'static>>();
};

impl<'db> IntoKind for ValTree<'db> {
    type Kind = ValTreeKind<'db>;

    fn kind(self) -> Self::Kind {
        *self.inner()
    }
}

impl<'db> ValTree<'db> {
    #[inline]
    // TODO: make this take `interner`, similarly to `Ty::new`?
    pub fn new(kind: ValTreeKind<'db>) -> Self {
        let kind = unsafe { std::mem::transmute::<ValTreeKind<'db>, ValTreeKind<'static>>(kind) };
        Self { interned: Interned::new_gc(ValTreeInterned(kind)) }
    }

    /// Returns the zero-sized valtree: `Branch([])`.
    pub fn zst(interner: DbInterner<'db>) -> Self {
        interner.default_types().consts.valtree_zst
    }

    pub fn is_zst(self) -> bool {
        matches!(self.inner(), ValTreeKind::Branch(consts) if consts.is_empty())
    }

    #[inline]
    pub fn inner(&self) -> &ValTreeKind<'db> {
        let inner = &self.interned.0;
        unsafe { std::mem::transmute::<&ValTreeKind<'static>, &ValTreeKind<'db>>(inner) }
    }

    pub fn from_scalar_int(_interner: DbInterner<'db>, i: ScalarInt) -> Self {
        ValTree::new(ValTreeKind::Leaf(i))
    }
}

impl std::fmt::Debug for ValTree<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.interned.fmt(f)
    }
}
