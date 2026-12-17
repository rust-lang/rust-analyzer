//! MIR and consteval.

extern crate ra_ap_rustc_abi as rustc_abi;
extern crate ra_ap_rustc_ast_ir as rustc_ast_ir;
extern crate ra_ap_rustc_type_ir as rustc_type_ir;

pub mod allocation;
pub mod consteval;
pub mod mir;
pub mod utils;

use hir_ty::{
    ParamEnvAndCrate,
    db::HirDatabase,
    next_solver::{Const, DbInterner, Ty},
};
use indexmap::IndexMap;
use macros::GenericTypeVisitable;
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::{
    allocation::Allocation,
    consteval::ConstEvalError,
    mir::{MirEvalError, VTableMap},
};

type ThinFxHashMap<K, V> = stdx::thin_map::ThinHashMap<K, V, rustc_hash::FxBuildHasher>;

/// A constant can have reference to other things. Memory map job is holding
/// the necessary bits of memory of the const eval session to keep the constant
/// meaningful.
#[derive(Debug, Default, Clone, PartialEq, Eq, GenericTypeVisitable)]
pub enum MemoryMap<'db> {
    #[default]
    Empty,
    Simple(Box<[u8]>),
    Complex(Box<ComplexMemoryMap<'db>>),
}

#[derive(Debug, Default, Clone, PartialEq, Eq, GenericTypeVisitable)]
pub struct ComplexMemoryMap<'db> {
    memory: IndexMap<usize, Box<[u8]>, FxBuildHasher>,
    vtable: VTableMap<'db>,
}

impl ComplexMemoryMap<'_> {
    fn insert(&mut self, addr: usize, val: Box<[u8]>) {
        match self.memory.entry(addr) {
            indexmap::map::Entry::Occupied(mut e) => {
                if e.get().len() < val.len() {
                    e.insert(val);
                }
            }
            indexmap::map::Entry::Vacant(e) => {
                e.insert(val);
            }
        }
    }
}

impl<'db> MemoryMap<'db> {
    pub fn vtable_ty(&self, id: usize) -> Result<Ty<'db>, MirEvalError<'db>> {
        match self {
            MemoryMap::Empty | MemoryMap::Simple(_) => Err(MirEvalError::InvalidVTableId(id)),
            MemoryMap::Complex(cm) => cm.vtable.ty(id),
        }
    }

    fn simple(v: Box<[u8]>) -> Self {
        MemoryMap::Simple(v)
    }

    /// This functions convert each address by a function `f` which gets the byte intervals and assign an address
    /// to them. It is useful when you want to load a constant with a memory map in a new memory. You can pass an
    /// allocator function as `f` and it will return a mapping of old addresses to new addresses.
    fn transform_addresses(
        &self,
        mut f: impl FnMut(&[u8], usize) -> Result<usize, MirEvalError<'db>>,
    ) -> Result<FxHashMap<usize, usize>, MirEvalError<'db>> {
        let mut transform = |(addr, val): (&usize, &[u8])| {
            let addr = *addr;
            let align = if addr == 0 { 64 } else { (addr - (addr & (addr - 1))).min(64) };
            f(val, align).map(|it| (addr, it))
        };
        match self {
            MemoryMap::Empty => Ok(Default::default()),
            MemoryMap::Simple(m) => transform((&0, m)).map(|(addr, val)| {
                let mut map = FxHashMap::with_capacity_and_hasher(1, rustc_hash::FxBuildHasher);
                map.insert(addr, val);
                map
            }),
            MemoryMap::Complex(cm) => {
                cm.memory.iter().map(|(addr, val)| transform((addr, val))).collect()
            }
        }
    }

    pub fn get(&self, addr: usize, size: usize) -> Option<&[u8]> {
        if size == 0 {
            Some(&[])
        } else {
            match self {
                MemoryMap::Empty => Some(&[]),
                MemoryMap::Simple(m) if addr == 0 => m.get(0..size),
                MemoryMap::Simple(_) => None,
                MemoryMap::Complex(cm) => cm.memory.get(&addr)?.get(0..size),
            }
        }
    }
}

pub fn add_gc_types(gc: &mut intern::GarbageCollector) {
    gc.add_storage::<crate::allocation::AllocationInterned>();

    gc.add_slice_storage::<crate::mir::ProjectionStorage>();
}

#[macro_export]
macro_rules! impl_db_methods {
    () => {
        fn const_eval<'db>(
            &'db self,
            def: ConstId,
            subst: GenericArgs<'db>,
            param_env: ParamEnvAndCrate<'db>,
        ) -> Const<'db> {
            $crate::consteval_result(
                self,
                param_env,
                $crate::consteval::const_eval(self, def, subst, Some(param_env)),
            )
        }

        fn anon_const_eval<'db>(
            &'db self,
            def: AnonConstId<'db>,
            subst: GenericArgs<'db>,
            param_env: ParamEnvAndCrate<'db>,
        ) -> Const<'db> {
            $crate::consteval_result(
                self,
                param_env,
                $crate::consteval::anon_const_eval(self, def, subst, Some(param_env)),
            )
        }

        fn const_eval_static<'db>(
            &'db self,
            def: StaticId,
            param_env: ParamEnvAndCrate<'db>,
        ) -> Const<'db> {
            $crate::consteval_result(
                self,
                param_env,
                $crate::consteval::const_eval_static(self, def),
            )
        }

        fn const_eval_discriminant<'db>(&'db self, def: EnumVariantId) -> Result<i128, ()> {
            $crate::consteval::const_eval_discriminant(self, def).map_err(drop)
        }

        fn try_const_usize<'db>(&'db self, c: Const<'db>) -> Option<u128> {
            $crate::consteval::try_const_usize(self, c)
        }

        fn try_const_isize<'db>(&'db self, c: Const<'db>) -> Option<i128> {
            $crate::consteval::try_const_isize(self, c)
        }
    };
}

#[doc(hidden)]
pub fn consteval_result<'db>(
    db: &'db dyn HirDatabase,
    param_env: ParamEnvAndCrate<'db>,
    result: Result<Allocation<'db>, &'db ConstEvalError<'db>>,
) -> Const<'db> {
    match result {
        Ok(it) => it.to_const(DbInterner::new_no_crate(db), param_env),
        Err(_) => Const::error(DbInterner::new_no_crate(db)),
    }
}
