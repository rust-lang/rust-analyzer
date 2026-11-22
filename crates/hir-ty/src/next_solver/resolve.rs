use rustc_type_ir::data_structures::DelayedMap;
use rustc_type_ir::inherent::*;
use rustc_type_ir::{
    InferConst, InferCtxtLike, InferTy, TypeFoldable, TypeFolder, TypeSuperFoldable,
    TypeVisitableExt,
};

use crate::next_solver::infer::InferCtxt;
use crate::next_solver::{
    Clauses, Const, ConstKind, DbInterner, Predicate, Region, RegionKind, Ty, TyKind,
};

///////////////////////////////////////////////////////////////////////////
// EAGER RESOLUTION

/// Resolves ty, region, and const vars to their inferred values or their root vars.
struct EagerResolver<'a, 'db> {
    delegate: &'a InferCtxt<'db>,
    /// We're able to use a cache here as the folder does not have any
    /// mutable state.
    cache: DelayedMap<Ty<'db>, Ty<'db>>,
}

pub(crate) fn eager_resolve_vars<'db, T: TypeFoldable<DbInterner<'db>>>(
    infcx: &InferCtxt<'db>,
    value: T,
) -> T {
    if value.has_infer() {
        let mut folder = EagerResolver::new(infcx);
        value.fold_with(&mut folder)
    } else {
        value
    }
}

impl<'a, 'db> EagerResolver<'a, 'db> {
    fn new(delegate: &'a InferCtxt<'db>) -> Self {
        EagerResolver { delegate, cache: Default::default() }
    }
}

impl<'db> TypeFolder<DbInterner<'db>> for EagerResolver<'_, 'db> {
    fn cx(&self) -> DbInterner<'db> {
        self.delegate.cx()
    }

    fn fold_ty(&mut self, t: Ty<'db>) -> Ty<'db> {
        match t.kind() {
            TyKind::Infer(InferTy::TyVar(vid)) => {
                let resolved = self.delegate.opportunistic_resolve_ty_var(vid);
                if t != resolved && resolved.has_infer() {
                    resolved.fold_with(self)
                } else {
                    resolved
                }
            }
            TyKind::Infer(InferTy::IntVar(vid)) => self.delegate.opportunistic_resolve_int_var(vid),
            TyKind::Infer(InferTy::FloatVar(vid)) => {
                self.delegate.opportunistic_resolve_float_var(vid)
            }
            _ => {
                if t.has_infer() {
                    if let Some(&ty) = self.cache.get(&t) {
                        return ty;
                    }
                    let res = t.super_fold_with(self);
                    assert!(self.cache.insert(t, res));
                    res
                } else {
                    t
                }
            }
        }
    }

    fn fold_region(&mut self, r: Region<'db>) -> Region<'db> {
        match r.kind() {
            RegionKind::ReVar(vid) => self.delegate.opportunistic_resolve_lt_var(vid),
            _ => r,
        }
    }

    fn fold_const(&mut self, c: Const<'db>) -> Const<'db> {
        match c.kind() {
            ConstKind::Infer(InferConst::Var(vid)) => {
                let resolved = self.delegate.opportunistic_resolve_ct_var(vid);
                if c != resolved && resolved.has_infer() {
                    resolved.fold_with(self)
                } else {
                    resolved
                }
            }
            _ => {
                if c.has_infer() {
                    c.super_fold_with(self)
                } else {
                    c
                }
            }
        }
    }

    fn fold_predicate(&mut self, p: Predicate<'db>) -> Predicate<'db> {
        if p.has_infer() { p.super_fold_with(self) } else { p }
    }

    fn fold_clauses(&mut self, c: Clauses<'db>) -> Clauses<'db> {
        if c.has_infer() { c.super_fold_with(self) } else { c }
    }
}
