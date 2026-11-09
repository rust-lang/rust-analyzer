use hir_def::{TraitId, TypeAliasId};
use macros::{TypeFoldable, TypeVisitable};
use rustc_type_ir::{TypeFoldable, TypeVisitable, set_aliases_to_non_rigid};
use salsa::SalsaValue;

use crate::next_solver::{
    Binder, Clauses, Const, DbInterner, EarlyBinder, FnSig, FnSigKind, GenericArg, GenericArgs,
    PolyFnSig, StoredBoundVarKinds, StoredClauses, StoredConst, StoredGenericArg,
    StoredGenericArgs, StoredTy, StoredTys, TraitRef, Ty, storeable::Storeable,
};

/// This is identical to [`rustc_type_ir::EarlyBinder`]. The reason we use is technical: we can't
/// store `EarlyBinder` in queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub struct StoredEarlyBinder<T>(T);

impl<T> StoredEarlyBinder<T> {
    #[inline]
    pub fn bind<'db>(cx: DbInterner<'db>, value: T) -> StoredEarlyBinder<<T as Storeable>::Stored>
    where
        T: TypeFoldable<DbInterner<'db>> + Storeable,
    {
        // Instantiation will require normalization.
        let value = set_aliases_to_non_rigid(cx, value).skip_normalization();
        StoredEarlyBinder(value.store())
    }

    #[inline]
    pub fn bind_no_rigid_aliases<'db>(value: T) -> StoredEarlyBinder<<T as Storeable>::Stored>
    where
        T: TypeVisitable<DbInterner<'db>> + Storeable,
    {
        use rustc_type_ir::TypeVisitableExt as _;
        debug_assert!(!value.has_rigid_aliases());
        StoredEarlyBinder(value.store())
    }

    #[inline]
    pub fn skip_binder(self) -> T {
        self.0
    }

    #[inline]
    pub fn as_ref(&self) -> StoredEarlyBinder<&T> {
        StoredEarlyBinder(&self.0)
    }

    #[inline]
    pub fn get_with<'db, 'a, R>(&'a self, f: impl FnOnce(&'a T) -> R) -> EarlyBinder<'db, R>
    where
        R: TypeVisitable<DbInterner<'db>>,
    {
        // We got rid of rigid aliases inside `T` when `Self::bind` was called, and we trust `f`
        // not to introduce any new rigid aliases. Worst case we hit the debug assertion inside
        // `EarlyBinder::bind_no_rigid_aliases`.
        EarlyBinder::bind_no_rigid_aliases(f(&self.0))
    }
}

impl StoredEarlyBinder<StoredTy> {
    #[inline]
    pub fn get<'db>(&self) -> EarlyBinder<'db, Ty<'db>> {
        self.get_with(|it| it.as_ref())
    }
}

impl StoredEarlyBinder<StoredConst> {
    #[inline]
    pub fn get<'db>(&self) -> EarlyBinder<'db, Const<'db>> {
        self.get_with(|it| it.as_ref())
    }
}

impl StoredEarlyBinder<StoredGenericArg> {
    #[inline]
    pub fn get<'db>(&self) -> EarlyBinder<'db, GenericArg<'db>> {
        self.get_with(|it| it.as_ref())
    }
}

impl StoredEarlyBinder<StoredClauses> {
    #[inline]
    pub fn get<'db>(&self) -> EarlyBinder<'db, Clauses<'db>> {
        self.get_with(|it| it.as_ref())
    }
}

impl StoredEarlyBinder<StoredPolyFnSig> {
    #[inline]
    pub fn get<'db>(&'db self) -> EarlyBinder<'db, PolyFnSig<'db>> {
        self.get_with(|it| it.get())
    }
}

impl StoredEarlyBinder<StoredTraitRef> {
    #[inline]
    pub fn get<'db>(&'db self, interner: DbInterner<'db>) -> EarlyBinder<'db, TraitRef<'db>> {
        self.get_with(|it| it.get(interner))
    }
}

impl StoredEarlyBinder<StoredAssocTypeRef> {
    #[inline]
    pub fn get<'db>(&'db self) -> EarlyBinder<'db, AssocTypeRef<'db>> {
        self.get_with(|it| it.get())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, SalsaValue)]
pub struct StoredPolyFnSig {
    bound_vars: StoredBoundVarKinds,
    sig: StoredFnSig,
}

impl StoredPolyFnSig {
    #[inline]
    pub fn new(sig: PolyFnSig<'_>) -> Self {
        let bound_vars = sig.bound_vars().store();
        Self { bound_vars, sig: StoredFnSig::new(sig.skip_binder()) }
    }

    #[inline]
    pub fn get(&self) -> PolyFnSig<'_> {
        Binder::bind_with_vars(self.sig.get(), self.bound_vars.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, TypeVisitable, TypeFoldable)]
pub struct StoredFnSig {
    inputs_and_output: StoredTys,
    #[type_visitable(ignore)]
    fn_sig_kind: FnSigKind<'static>,
}

impl StoredFnSig {
    #[inline]
    pub fn new(sig: FnSig<'_>) -> Self {
        Self {
            inputs_and_output: sig.inputs_and_output.store(),
            fn_sig_kind: FnSigKind::new(
                sig.fn_sig_kind.abi(),
                sig.fn_sig_kind.safety(),
                sig.fn_sig_kind.c_variadic(),
                sig.fn_sig_kind.splatted(),
                // this is used by `FnSigKind::new` to check the previous argument, but we know that
                // the latter is valid (as it comes from an existing `FnSigKind`), so pass a dummy
                // value
                usize::MAX,
            )
            .expect("we copy an existing `FnSigKind` verbatim, so it should be valid"),
        }
    }

    #[inline]
    pub fn get(&self) -> FnSig<'_> {
        FnSig { inputs_and_output: self.inputs_and_output.as_ref(), fn_sig_kind: self.fn_sig_kind }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, TypeVisitable, TypeFoldable, SalsaValue)]
pub struct StoredTraitRef {
    #[type_visitable(ignore)]
    def_id: TraitId,
    args: StoredGenericArgs,
}

impl StoredTraitRef {
    #[inline]
    pub fn new(trait_ref: TraitRef<'_>) -> Self {
        Self { def_id: trait_ref.def_id.0, args: trait_ref.args.store() }
    }

    #[inline]
    pub fn get<'db>(&'db self, interner: DbInterner<'db>) -> TraitRef<'db> {
        TraitRef::new_from_args(interner, self.def_id.into(), self.args.as_ref())
    }
}

/// Like [`TraitRef`], but for assoc types
#[derive(Debug, Clone, PartialEq, Eq, Hash, TypeVisitable, TypeFoldable)]
pub struct AssocTypeRef<'db> {
    #[type_visitable(ignore)]
    pub assoc_type: TypeAliasId,
    pub args: GenericArgs<'db>,
}

/// Like [`StoredTraitRef`], but for assoc types
#[derive(Debug, Clone, PartialEq, Eq, Hash, TypeVisitable, TypeFoldable, SalsaValue)]
pub struct StoredAssocTypeRef {
    #[type_visitable(ignore)]
    pub assoc_type: TypeAliasId,
    pub args: StoredGenericArgs,
}

impl StoredAssocTypeRef {
    #[inline]
    pub fn new<'db>(assoc_type_ref: AssocTypeRef<'db>) -> Self {
        let AssocTypeRef { assoc_type, args } = assoc_type_ref;
        Self { assoc_type, args: args.store() }
    }

    #[inline]
    pub fn get<'db>(&'db self) -> AssocTypeRef<'db> {
        AssocTypeRef { assoc_type: self.assoc_type, args: self.args.as_ref() }
    }
}
