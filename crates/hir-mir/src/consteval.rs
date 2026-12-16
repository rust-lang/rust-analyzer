//! Constant evaluation details

use hir_def::{
    ConstId, EnumVariantId, HasModule, StaticId, attrs::AttrFlags, expr_store::Body, hir::Expr,
};
use hir_expand::Lookup;
use hir_ty::{
    ParamEnvAndCrate,
    db::{AnonConstId, GeneralConstId, HirDatabase},
    next_solver::{
        Const, ConstKind, FreeConstAliasId, GeneralConstIdWrapper, GenericArgs,
        InherentAssocConstId, StoredGenericArgs, TraitAssocConstId, UnevaluatedConstKind,
        default_types,
    },
    traits::StoredParamEnvAndCrate,
};
use rustc_type_ir::inherent::IntoKind as _;
use salsa::SalsaValue;

use crate::{
    allocation::{Allocation, StoredAllocation},
    mir::{IsSigned, MirEvalError, MirLowerError, interpret_mir, monomorphized_mir_body, pad16},
};

#[derive(Debug, Clone, PartialEq, Eq, SalsaValue)]
pub enum ConstEvalError<'db> {
    MirLowerError(MirLowerError<'db>),
    MirEvalError(MirEvalError<'db>),
}

impl<'db> From<MirLowerError<'db>> for ConstEvalError<'db> {
    fn from(value: MirLowerError<'db>) -> Self {
        match value {
            MirLowerError::ConstEvalError(_, e) => *e,
            _ => ConstEvalError::MirLowerError(value),
        }
    }
}

impl<'db> From<&MirLowerError<'db>> for ConstEvalError<'db> {
    fn from(value: &MirLowerError<'db>) -> Self {
        value.clone().into()
    }
}

impl<'db> From<MirEvalError<'db>> for ConstEvalError<'db> {
    fn from(value: MirEvalError<'db>) -> Self {
        ConstEvalError::MirEvalError(value)
    }
}

pub fn allocation_as_usize(ec: Allocation<'_>) -> u128 {
    u128::from_le_bytes(pad16(&ec.memory, IsSigned::No))
}

pub fn try_const_usize<'db>(db: &'db dyn HirDatabase, c: Const<'db>) -> Option<u128> {
    match c.kind() {
        ConstKind::Param(_) => None,
        ConstKind::Infer(_) => None,
        ConstKind::Bound(_, _) => None,
        ConstKind::Placeholder(_) => None,
        ConstKind::Unevaluated(unevaluated_const) => match unevaluated_const.kind {
            UnevaluatedConstKind::Projection { def_id: TraitAssocConstId(id) }
            | UnevaluatedConstKind::Inherent { def_id: InherentAssocConstId(id) }
            | UnevaluatedConstKind::Free { def_id: FreeConstAliasId(id) }
            | UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::ConstId(id)),
            } => {
                let subst = unevaluated_const.args;
                let ec = const_eval(db, id, subst, None).ok()?;
                Some(allocation_as_usize(ec))
            }
            UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::StaticId(id)),
            } => {
                let ec = const_eval_static(db, id).ok()?;
                Some(allocation_as_usize(ec))
            }
            UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::AnonConstId(id)),
            } => {
                let subst = unevaluated_const.args;
                let ec = anon_const_eval(db, id, subst, None).ok()?;
                Some(allocation_as_usize(ec))
            }
        },
        ConstKind::Value(val) => {
            if val.ty == default_types().types.usize {
                Some(val.value.inner().to_leaf().to_uint_unchecked())
            } else {
                None
            }
        }
        ConstKind::Error(_) => None,
        ConstKind::Expr(_) => None,
    }
}

pub fn allocation_as_isize(ec: Allocation<'_>) -> i128 {
    i128::from_le_bytes(pad16(&ec.memory, IsSigned::Yes))
}

pub fn try_const_isize<'db>(db: &'db dyn HirDatabase, c: Const<'db>) -> Option<i128> {
    match c.kind() {
        ConstKind::Param(_) => None,
        ConstKind::Infer(_) => None,
        ConstKind::Bound(_, _) => None,
        ConstKind::Placeholder(_) => None,
        ConstKind::Unevaluated(unevaluated_const) => match unevaluated_const.kind {
            UnevaluatedConstKind::Projection { def_id: TraitAssocConstId(id) }
            | UnevaluatedConstKind::Inherent { def_id: InherentAssocConstId(id) }
            | UnevaluatedConstKind::Free { def_id: FreeConstAliasId(id) }
            | UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::ConstId(id)),
            } => {
                let subst = unevaluated_const.args;
                let ec = const_eval(db, id, subst, None).ok()?;
                Some(allocation_as_isize(ec))
            }
            UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::StaticId(id)),
            } => {
                let ec = const_eval_static(db, id).ok()?;
                Some(allocation_as_isize(ec))
            }
            UnevaluatedConstKind::Anon {
                def_id: GeneralConstIdWrapper(GeneralConstId::AnonConstId(id)),
            } => {
                let subst = unevaluated_const.args;
                let ec = anon_const_eval(db, id, subst, None).ok()?;
                Some(allocation_as_isize(ec))
            }
        },
        ConstKind::Value(val) => {
            if val.ty == default_types().types.isize {
                Some(val.value.inner().to_leaf().to_int_unchecked())
            } else {
                None
            }
        }
        ConstKind::Error(_) => None,
        ConstKind::Expr(_) => None,
    }
}

#[salsa::tracked(cycle_result = const_eval_discriminant_cycle_result, returns(clone))]
pub fn const_eval_discriminant<'db>(
    db: &'db dyn HirDatabase,
    variant_id: EnumVariantId,
) -> Result<i128, ConstEvalError<'db>> {
    let def = variant_id.into();
    let body = Body::of(db, def);
    let loc = variant_id.lookup(db);
    if matches!(body[body.root_expr()], Expr::Missing) {
        let prev_idx = loc.index(db).checked_sub(1);
        let value = match prev_idx {
            Some(prev_idx) => {
                1 + const_eval_discriminant(db, loc.parent.enum_variants(db).variants[prev_idx].0)?
            }
            _ => 0,
        };
        return Ok(value);
    }

    let repr = AttrFlags::repr(db, loc.parent.into());
    let is_signed = repr.and_then(|repr| repr.int).is_none_or(|int| int.is_signed());

    let mir_body = monomorphized_mir_body(
        db,
        def.into(),
        GenericArgs::empty().store(),
        ParamEnvAndCrate {
            param_env: db.trait_environment(def.generic_def(db)),
            krate: def.krate(db),
        }
        .store(),
    )?;
    let c = interpret_mir(db, mir_body, false, None)?.0?;
    let c = if is_signed { allocation_as_isize(c) } else { allocation_as_usize(c) as i128 };
    Ok(c)
}

fn const_eval_discriminant_cycle_result<'db>(
    _: &'db dyn HirDatabase,
    _: salsa::Id,
    _: EnumVariantId,
) -> Result<i128, ConstEvalError<'db>> {
    Err(ConstEvalError::MirLowerError(MirLowerError::Loop))
}

pub fn const_eval<'db>(
    db: &'db dyn HirDatabase,
    def: ConstId,
    subst: GenericArgs<'db>,
    trait_env: Option<ParamEnvAndCrate<'db>>,
) -> Result<Allocation<'db>, &'db ConstEvalError<'db>> {
    return match const_eval_query(db, def, subst.store(), trait_env.map(|env| env.store())) {
        Ok(konst) => Ok(konst.as_ref()),
        Err(err) => Err(err),
    };

    #[salsa::tracked(returns(ref), cycle_result = const_eval_cycle_result)]
    fn const_eval_query<'db>(
        db: &'db dyn HirDatabase,
        def: ConstId,
        subst: StoredGenericArgs,
        trait_env: Option<StoredParamEnvAndCrate>,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        let body = monomorphized_mir_body(
            db,
            def.into(),
            subst,
            ParamEnvAndCrate { param_env: db.trait_environment(def.into()), krate: def.krate(db) }
                .store(),
        )?;
        let c = interpret_mir(db, body, false, trait_env.as_ref().map(|env| env.as_ref(db)))?.0?;
        Ok(c.store())
    }

    fn const_eval_cycle_result<'db>(
        _: &'db dyn HirDatabase,
        _: salsa::Id,
        _: ConstId,
        _: StoredGenericArgs,
        _: Option<StoredParamEnvAndCrate>,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        Err(ConstEvalError::MirLowerError(MirLowerError::Loop))
    }
}

pub fn anon_const_eval<'db>(
    db: &'db dyn HirDatabase,
    def: AnonConstId<'db>,
    subst: GenericArgs<'db>,
    trait_env: Option<ParamEnvAndCrate<'db>>,
) -> Result<Allocation<'db>, &'db ConstEvalError<'db>> {
    return match anon_const_eval_query(db, def, subst.store(), trait_env.map(|env| env.store())) {
        Ok(konst) => Ok(konst.as_ref()),
        Err(err) => Err(err),
    };

    #[salsa::tracked(returns(ref), cycle_result = anon_const_eval_cycle_result)]
    fn anon_const_eval_query<'db>(
        db: &'db dyn HirDatabase,
        def: AnonConstId<'db>,
        subst: StoredGenericArgs,
        trait_env: Option<StoredParamEnvAndCrate>,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        let body = monomorphized_mir_body(
            db,
            def.into(),
            subst,
            ParamEnvAndCrate {
                param_env: db.trait_environment(def.loc(db).owner.generic_def(db)),
                krate: def.krate(db),
            }
            .store(),
        )?;
        let c = interpret_mir(db, body, false, trait_env.as_ref().map(|env| env.as_ref(db)))?.0?;
        Ok(c.store())
    }

    fn anon_const_eval_cycle_result<'db>(
        _: &'db dyn HirDatabase,
        _: salsa::Id,
        _: AnonConstId<'db>,
        _: StoredGenericArgs,
        _: Option<StoredParamEnvAndCrate>,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        Err(ConstEvalError::MirLowerError(MirLowerError::Loop))
    }
}

pub fn const_eval_static<'db>(
    db: &'db dyn HirDatabase,
    def: StaticId,
) -> Result<Allocation<'db>, &'db ConstEvalError<'db>> {
    return match const_eval_static_query(db, def) {
        Ok(konst) => Ok(konst.as_ref()),
        Err(err) => Err(err),
    };

    #[salsa::tracked(returns(ref), cycle_result = const_eval_static_cycle_result)]
    fn const_eval_static_query<'db>(
        db: &'db dyn HirDatabase,
        def: StaticId,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        let body = monomorphized_mir_body(
            db,
            def.into(),
            GenericArgs::empty().store(),
            ParamEnvAndCrate { param_env: db.trait_environment(def.into()), krate: def.krate(db) }
                .store(),
        )?;
        let c = interpret_mir(db, body, false, None)?.0?;
        Ok(c.store())
    }

    fn const_eval_static_cycle_result<'db>(
        _: &'db dyn HirDatabase,
        _: salsa::Id,
        _: StaticId,
    ) -> Result<StoredAllocation, ConstEvalError<'db>> {
        Err(ConstEvalError::MirLowerError(MirLowerError::Loop))
    }
}
