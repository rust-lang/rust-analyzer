use rustc_next_trait_solver::{
    normalize::NormalizationWasAmbiguous, placeholder::BoundVarReplacer,
    solve::SolverDelegateEvalExt,
};
use rustc_type_ir::{
    FallibleTypeFolder, Flags, InferConst, InferCtxtLike, InferTy, Interner, IsRigid,
    ProjectionPredicate, TypeFoldable, TypeFolder, TypeSuperFoldable, TypeSuperVisitable,
    TypeVisitable, TypeVisitableExt, TypeVisitor, UniverseIndex,
    data_structures::ensure_sufficient_stack,
    inherent::{IntoKind, Predicate as _, Term as _},
    solve::Certainty,
};

use crate::next_solver::{
    AliasTerm, Binder, Const, ConstKind, DbInterner, Goal, ParamEnv, Predicate, Region, RegionKind,
    SolverContext, Term, Ty, TyKind, Unnormalized,
    fulfill::{FulfillmentCtxt, NextSolverError},
    infer::{
        InferCtxt, Normalized,
        at::At,
        traits::{Obligation, ObligationCause, PredicateObligations},
    },
    resolve,
    util::PlaceholderReplacer,
};

/// see `normalize_with_universes`.
pub fn normalize<'db, T>(at: At<'_, 'db>, value: Unnormalized<'db, T>) -> Normalized<'db, T>
where
    T: TypeFoldable<DbInterner<'db>>,
{
    normalize_with_universes(at, value, vec![])
}

/// Like `deeply_normalize`, but we handle ambiguity and inference variables in this routine.
/// The behavior should be same as the old solver.
/// For error, we return an infer var plus the failed obligation.
/// For ambiguity, we have two cases:
///   - has_escaping_bound_vars: return the original alias.
///   - otherwise: return the normalized result. It can be (partially) inferred
///     even if the evaluation result is ambiguous.
fn normalize_with_universes<'db, T>(
    at: At<'_, 'db>,
    value: Unnormalized<'db, T>,
    universes: Vec<Option<UniverseIndex>>,
) -> Normalized<'db, T>
where
    T: TypeFoldable<DbInterner<'db>>,
{
    let infcx = at.infcx;
    let value = value.skip_normalization();
    let value = infcx.resolve_vars_if_possible(value);

    if !infcx.interner.renormalize_rigid_aliases() && !value.has_non_rigid_aliases() {
        return Normalized { value, obligations: Default::default() };
    }

    let original_value = value.clone();
    let mut stalled_goals = vec![];
    let mut folder = NormalizationFolder::new(infcx, universes.clone(), |alias_term| {
        let delegate = <&SolverContext<'db>>::from(infcx);
        let infer_term = delegate.next_term_var_of_alias_kind(alias_term, at.cause.span());
        let predicate = ProjectionPredicate { projection_term: alias_term, term: infer_term };
        let goal = Goal::new(infcx.interner, at.param_env, predicate);
        let result = match delegate.evaluate_root_goal(goal, at.cause.span(), None) {
            Ok(result) => result,
            Err(err) => return Err(err),
        };
        let normalized = infcx.resolve_vars_if_possible(infer_term);
        let normalization_was_ambiguous = match result.certainty {
            Certainty::Yes => NormalizationWasAmbiguous::No,
            Certainty::Maybe { .. } => {
                stalled_goals.push(result.goal);
                NormalizationWasAmbiguous::Yes
            }
        };
        Ok((normalized, normalization_was_ambiguous))
    });
    if let Ok(value) = value.try_fold_with(&mut folder) {
        let obligations = stalled_goals
            .into_iter()
            .map(|goal| {
                Obligation::new(infcx.interner, at.cause.clone(), goal.param_env, goal.predicate)
            })
            .collect();
        Normalized { value, obligations }
    } else {
        let mut replacer = ReplaceAliasWithInfer { at, obligations: Default::default(), universes };
        let value = original_value.fold_with(&mut replacer);
        Normalized { value, obligations: replacer.obligations }
    }
}

struct ReplaceAliasWithInfer<'me, 'db> {
    at: At<'me, 'db>,
    obligations: PredicateObligations<'db>,
    universes: Vec<Option<UniverseIndex>>,
}

impl<'me, 'db> ReplaceAliasWithInfer<'me, 'db> {
    fn term_to_infer(&mut self, alias_term: AliasTerm<'db>) -> Term<'db> {
        let infcx = self.at.infcx;
        let infer_term = infcx.next_term_var_of_alias_kind(alias_term, self.at.cause.span());
        let obligation = Obligation::new(
            infcx.interner,
            self.at.cause.clone(),
            self.at.param_env,
            ProjectionPredicate { projection_term: alias_term, term: infer_term },
        );
        self.obligations.push(obligation);
        infer_term
    }
}

impl<'me, 'db> TypeFolder<DbInterner<'db>> for ReplaceAliasWithInfer<'me, 'db> {
    fn cx(&self) -> DbInterner<'db> {
        self.at.infcx.interner
    }

    fn fold_binder<T: TypeFoldable<DbInterner<'db>>>(
        &mut self,
        t: Binder<'db, T>,
    ) -> Binder<'db, T> {
        self.universes.push(None);
        let t = t.super_fold_with(self);
        self.universes.pop();
        t
    }

    fn fold_ty(&mut self, ty: Ty<'db>) -> Ty<'db> {
        if !self.cx().renormalize_rigid_aliases() && !ty.has_non_rigid_aliases() {
            return ty;
        }

        let ty = ty.super_fold_with(self);
        let TyKind::Alias(orig_is_rigid, alias) = ty.kind() else { return ty };
        if !self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            return ty;
        }

        if ty.has_escaping_bound_vars() {
            let (replaced, ..) =
                BoundVarReplacer::replace_bound_vars(self.at.infcx, &mut self.universes, alias);
            let _ = self.term_to_infer(replaced.into());
            ty
        } else {
            self.term_to_infer(alias.into()).expect_type()
        }
    }

    fn fold_const(&mut self, ct: Const<'db>) -> Const<'db> {
        if !self.cx().renormalize_rigid_aliases() && !ct.has_non_rigid_aliases() {
            return ct;
        }

        let ct = ct.super_fold_with(self);
        let ConstKind::Alias(orig_is_rigid, alias_const) = ct.kind() else { return ct };
        if !self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            return ct;
        }

        if ct.has_escaping_bound_vars() {
            let (replaced, ..) = BoundVarReplacer::replace_bound_vars(
                self.at.infcx,
                &mut self.universes,
                alias_const,
            );
            let _ = self.term_to_infer(replaced.into());
            ct
        } else {
            self.term_to_infer(alias_const.into()).expect_const()
        }
    }
}

/// Deeply normalize all aliases in `value`. This does not handle inference and expects
/// its input to be already fully resolved.
pub fn deeply_normalize<'db, T>(
    at: At<'_, 'db>,
    value: Unnormalized<'db, T>,
) -> Result<T, Vec<NextSolverError<'db>>>
where
    T: TypeFoldable<DbInterner<'db>>,
{
    assert!(!value.as_ref().skip_normalization().has_escaping_bound_vars());
    deeply_normalize_with_skipped_universes(at, value, vec![])
}

/// Deeply normalize all aliases in `value`. This does not handle inference and expects
/// its input to be already fully resolved.
///
/// Additionally takes a list of universes which represents the binders which have been
/// entered before passing `value` to the function. This is currently needed for
/// `normalize_erasing_regions`, which skips binders as it walks through a type.
pub fn deeply_normalize_with_skipped_universes<'db, T>(
    at: At<'_, 'db>,
    value: Unnormalized<'db, T>,
    universes: Vec<Option<UniverseIndex>>,
) -> Result<T, Vec<NextSolverError<'db>>>
where
    T: TypeFoldable<DbInterner<'db>>,
{
    let (value, coroutine_goals) =
        deeply_normalize_with_skipped_universes_and_ambiguous_coroutine_goals(
            at, value, universes,
        )?;
    assert_eq!(coroutine_goals, vec![]);

    Ok(value)
}

/// Deeply normalize all aliases in `value`. This does not handle inference and expects
/// its input to be already fully resolved.
///
/// Additionally takes a list of universes which represents the binders which have been
/// entered before passing `value` to the function. This is currently needed for
/// `normalize_erasing_regions`, which skips binders as it walks through a type.
///
/// This returns a set of stalled obligations involving coroutines if the typing mode of
/// the underlying infcx has any stalled coroutine def ids.
pub fn deeply_normalize_with_skipped_universes_and_ambiguous_coroutine_goals<'db, T>(
    at: At<'_, 'db>,
    value: Unnormalized<'db, T>,
    universes: Vec<Option<UniverseIndex>>,
) -> Result<(T, Vec<Goal<'db, Predicate<'db>>>), Vec<NextSolverError<'db>>>
where
    T: TypeFoldable<DbInterner<'db>>,
{
    let Normalized { value, obligations } = normalize_with_universes(at, value, universes);

    let mut fulfill_cx = FulfillmentCtxt::new(at.infcx);
    for pred in obligations {
        fulfill_cx.register_predicate_obligation(at.infcx, pred);
    }

    let errors = fulfill_cx.try_evaluate_obligations(at.infcx);
    if !errors.is_empty() {
        return Err(errors);
    }

    let stalled_coroutine_goals = fulfill_cx
        .drain_stalled_obligations_for_coroutines(at.infcx)
        .into_iter()
        .map(|obl| obl.as_goal())
        .collect();

    let errors = fulfill_cx.collect_remaining_errors(at.infcx);
    if !errors.is_empty() {
        return Err(errors);
    }

    Ok((value, stalled_coroutine_goals))
}

/// This folder normalizes value and collects ambiguous goals.
///
/// Note that for ambiguous alias which contains escaping bound vars,
/// we just return the original alias and don't collect the ambiguous goal.
pub struct NormalizationFolder<'a, 'db, F> {
    infcx: &'a InferCtxt<'db>,
    universes: Vec<Option<UniverseIndex>>,
    normalize: F,
}

#[derive(PartialEq, Eq)]
enum HasEscapingBoundVars {
    Yes,
    No,
}

/// Finds the max universe present in infer vars.
struct MaxUniverse<'a, 'db> {
    infcx: &'a InferCtxt<'db>,
    max_universe: UniverseIndex,
}

impl<'a, 'db> MaxUniverse<'a, 'db> {
    fn new(infcx: &'a InferCtxt<'db>) -> Self {
        MaxUniverse { infcx, max_universe: UniverseIndex::ROOT }
    }

    fn max_universe(self) -> UniverseIndex {
        self.max_universe
    }
}

impl<'a, 'db> TypeVisitor<DbInterner<'db>> for MaxUniverse<'a, 'db> {
    type Result = ();

    fn visit_ty(&mut self, t: Ty<'db>) {
        if !t.has_infer() {
            return;
        }

        if let TyKind::Infer(InferTy::TyVar(vid)) = t.kind() {
            // We shallow resolved the infer var before.
            // So it should be a unresolved infer var with an universe.
            self.max_universe = self.max_universe.max(self.infcx.universe_of_ty(vid).unwrap());
        }

        t.super_visit_with(self)
    }

    fn visit_const(&mut self, c: Const<'db>) {
        if !c.has_infer() {
            return;
        }

        if let ConstKind::Infer(InferConst::Var(vid)) = c.kind() {
            // We shallow resolved the infer var before.
            // So it should be a unresolved infer var with an universe.
            self.max_universe = self.max_universe.max(self.infcx.universe_of_ct(vid).unwrap());
        }

        c.super_visit_with(self)
    }

    fn visit_region(&mut self, r: Region<'db>) {
        if let RegionKind::ReVar(vid) = r.kind() {
            self.max_universe = self.max_universe.max(self.infcx.universe_of_lt(vid).unwrap());
        }
    }
}

impl<'a, 'db, F, E> NormalizationFolder<'a, 'db, F>
where
    F: FnMut(AliasTerm<'db>) -> Result<(Term<'db>, NormalizationWasAmbiguous), E>,
{
    pub fn new(
        infcx: &'a InferCtxt<'db>,
        universes: Vec<Option<UniverseIndex>>,
        normalize: F,
    ) -> Self {
        Self { infcx, universes, normalize }
    }

    fn normalize_alias_term(
        &mut self,
        alias_term: AliasTerm<'db>,
        has_escaping: HasEscapingBoundVars,
    ) -> Result<Option<Term<'db>>, E> {
        let (normalized, normalization_was_ambiguous) = (self.normalize)(alias_term)?;

        // Return ambiguous higher ranked alias as is, if
        //   - it contains escaping vars, and
        //   - the normalized term contains infer vars which may mention
        //     temporary placeholders after we've already mapped them back
        //     to bound vars.
        //
        // We can normalize the ambiguous alias again after the binder is instantiated.
        if normalization_was_ambiguous == NormalizationWasAmbiguous::Yes
            && has_escaping == HasEscapingBoundVars::Yes
        {
            let mut visitor = MaxUniverse::new(self.infcx);
            normalized.visit_with(&mut visitor);
            let max_universe = visitor.max_universe();
            if max_universe.can_name(self.universes.first().unwrap().unwrap()) {
                return Ok(None);
            }
        }

        Ok(Some(normalized))
    }
}

impl<'a, 'db, F, E> FallibleTypeFolder<DbInterner<'db>> for NormalizationFolder<'a, 'db, F>
where
    F: FnMut(AliasTerm<'db>) -> Result<(Term<'db>, NormalizationWasAmbiguous), E>,
{
    type Error = E;

    fn cx(&self) -> DbInterner<'db> {
        self.infcx.cx()
    }

    fn try_fold_binder<T: TypeFoldable<DbInterner<'db>>>(
        &mut self,
        t: Binder<'db, T>,
    ) -> Result<Binder<'db, T>, Self::Error> {
        self.universes.push(None);
        let t = t.try_super_fold_with(self)?;
        self.universes.pop();
        Ok(t)
    }

    fn try_fold_ty(&mut self, ty: Ty<'db>) -> Result<Ty<'db>, Self::Error> {
        let infcx = self.infcx;
        let original = ty;

        if !self.cx().renormalize_rigid_aliases() && !ty.has_non_rigid_aliases() {
            return Ok(ty);
        }

        // With eager normalization, we should normalize the args of alias before
        // normalizing the alias itself.
        let ty = ty.try_super_fold_with(self)?;
        let TyKind::Alias(orig_is_rigid, alias_ty) = ty.kind() else { return Ok(ty) };
        // We support ambiguous aliases inside rigid alias. So we still recognize
        // the rigidness of the outer alias.
        if !self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            return Ok(ty);
        }

        let normalized = if ty.has_escaping_bound_vars() {
            let (alias_ty, mapped_regions, mapped_types, mapped_consts) =
                BoundVarReplacer::replace_bound_vars(infcx, &mut self.universes, alias_ty);
            let Some(result) = ensure_sufficient_stack(|| {
                self.normalize_alias_term(alias_ty.into(), HasEscapingBoundVars::Yes)
            })?
            else {
                return Ok(ty);
            };

            PlaceholderReplacer::replace_placeholders(
                &*infcx,
                mapped_regions,
                mapped_types,
                mapped_consts,
                &self.universes,
                result.expect_ty(),
            )
        } else {
            ensure_sufficient_stack(|| {
                self.normalize_alias_term(alias_ty.into(), HasEscapingBoundVars::No)
            })?
            .map(|term| term.expect_ty())
            .unwrap_or(ty)
        };

        if self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            // find out missing typing env change.
            let original = resolve::eager_resolve_vars(infcx, original);
            let normalized = resolve::eager_resolve_vars(infcx, normalized);
            assert_eq!(original, normalized, "rigid alias is further normalized");
        }
        Ok(normalized)
    }

    fn try_fold_const(&mut self, ct: Const<'db>) -> Result<Const<'db>, Self::Error> {
        let infcx = self.infcx;
        let original = ct;

        if !self.cx().renormalize_rigid_aliases() && !ct.has_non_rigid_aliases() {
            return Ok(ct);
        }

        // With eager normalization, we should normalize the args of alias before
        // normalizing the alias itself.
        let ct = ct.try_super_fold_with(self)?;
        let ConstKind::Alias(orig_is_rigid, alias_const) = ct.kind() else { return Ok(ct) };
        // We support ambiguous aliases inside rigid alias. So we still recognize
        // the rigidness of the outer alias.
        if !self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            return Ok(ct);
        }

        let normalized = if ct.has_escaping_bound_vars() {
            let (alias_const, mapped_regions, mapped_types, mapped_consts) =
                BoundVarReplacer::replace_bound_vars(infcx, &mut self.universes, alias_const);
            let Some(result) = ensure_sufficient_stack(|| {
                self.normalize_alias_term(alias_const.into(), HasEscapingBoundVars::Yes)
            })?
            else {
                return Ok(ct);
            };
            PlaceholderReplacer::replace_placeholders(
                infcx,
                mapped_regions,
                mapped_types,
                mapped_consts,
                &self.universes,
                result.expect_const(),
            )
        } else {
            ensure_sufficient_stack(|| {
                self.normalize_alias_term(alias_const.into(), HasEscapingBoundVars::No)
            })?
            .map(|term| term.expect_const())
            .unwrap_or(ct)
        };

        if self.cx().renormalize_rigid_aliases() && orig_is_rigid == IsRigid::Yes {
            // find out missing typing env change.
            let original = resolve::eager_resolve_vars(infcx, original);
            let normalized = resolve::eager_resolve_vars(infcx, normalized);
            assert_eq!(original, normalized, "rigid alias is further normalized");
        }

        Ok(normalized)
    }

    fn try_fold_predicate(&mut self, p: Predicate<'db>) -> Result<Predicate<'db>, Self::Error> {
        if p.allow_normalization() { p.try_super_fold_with(self) } else { Ok(p) }
    }
}

// Deeply normalize a value and return it
pub(crate) fn deeply_normalize_for_diagnostics<'db, T: TypeFoldable<DbInterner<'db>>>(
    infcx: &InferCtxt<'db>,
    param_env: ParamEnv<'db>,
    t: T,
) -> T {
    t.fold_with(&mut DeeplyNormalizeForDiagnosticsFolder {
        at: infcx.at(&ObligationCause::dummy(), param_env),
    })
}

struct DeeplyNormalizeForDiagnosticsFolder<'a, 'db> {
    at: At<'a, 'db>,
}

impl<'db> TypeFolder<DbInterner<'db>> for DeeplyNormalizeForDiagnosticsFolder<'_, 'db> {
    fn cx(&self) -> DbInterner<'db> {
        self.at.infcx.interner
    }

    fn fold_ty(&mut self, ty: Ty<'db>) -> Ty<'db> {
        let infcx = self.at.infcx;
        let result: Result<_, Vec<_>> = infcx.commit_if_ok(|_| {
            deeply_normalize_with_skipped_universes_and_ambiguous_coroutine_goals(
                self.at,
                Unnormalized::new_wip(ty),
                vec![None; ty.outer_exclusive_binder().as_usize()],
            )
        });
        match result {
            Ok((ty, _)) => ty,
            Err(_) => ty.super_fold_with(self),
        }
    }

    fn fold_const(&mut self, ct: Const<'db>) -> Const<'db> {
        let infcx = self.at.infcx;
        let result: Result<_, Vec<_>> = infcx.commit_if_ok(|_| {
            deeply_normalize_with_skipped_universes_and_ambiguous_coroutine_goals(
                self.at,
                Unnormalized::new_wip(ct),
                vec![None; ct.outer_exclusive_binder().as_usize()],
            )
        });
        match result {
            Ok((ct, _)) => ct,
            Err(_) => ct.super_fold_with(self),
        }
    }
}
