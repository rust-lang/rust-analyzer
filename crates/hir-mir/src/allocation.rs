//! [`Allocation`] is the result of MIR interpretation: some const value, not necessarily representable in the type system
//! (as opposed to [`Const`], which is a type-system const representation).

use std::{fmt, hash::Hash};

use hir_ty::{
    ParamEnvAndCrate,
    next_solver::{
        Const, Consts, DbInterner, ScalarInt, Ty, TyKind, ValTreeKind, WorldExposer, impl_gc_visit,
        impl_stored_interned,
    },
};
use intern::{Interned, InternedRef, impl_internable};
use macros::GenericTypeVisitable;
use rustc_abi::Size;
use rustc_type_ir::{GenericTypeVisitable, inherent::IntoKind as _};
use stdx::never;

use crate::{
    MemoryMap,
    consteval::try_const_usize,
    mir::{IsSigned, pad16},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Allocation<'db> {
    interned: InternedRef<'db, AllocationInterned>,
}

impl<'db> Allocation<'db> {
    pub fn new(data: AllocationData<'db>) -> Self {
        let data =
            unsafe { std::mem::transmute::<AllocationData<'db>, AllocationData<'static>>(data) };
        Self { interned: Interned::new_gc(AllocationInterned(data)) }
    }

    pub fn to_const(
        self,
        interner: DbInterner<'db>,
        param_env: ParamEnvAndCrate<'db>,
    ) -> Const<'db> {
        allocation_to_const(interner, self.ty, &self.memory, &self.memory_map, param_env)
    }
}

fn allocation_to_const<'db>(
    interner: DbInterner<'db>,
    ty: Ty<'db>,
    memory: &[u8],
    memory_map: &MemoryMap<'db>,
    param_env: ParamEnvAndCrate<'db>,
) -> Const<'db> {
    let Ok(data_layout) = interner.db.target_data_layout(param_env.krate) else {
        return Const::error(interner);
    };
    let valtree = match ty.kind() {
        TyKind::Bool => ValTreeKind::Leaf(ScalarInt::from(memory[0] != 0)),
        TyKind::Char => {
            let it = u128::from_le_bytes(pad16(memory, IsSigned::No)) as u32;
            let Ok(c) = char::try_from(it) else {
                return Const::error(interner);
            };
            ValTreeKind::Leaf(ScalarInt::from(c))
        }
        TyKind::Int(int) => {
            let it = i128::from_le_bytes(pad16(memory, IsSigned::Yes));
            let size = int.bit_width().map(Size::from_bits).unwrap_or(data_layout.pointer_size());
            let scalar = ScalarInt::try_from_int(it, size).unwrap();
            ValTreeKind::Leaf(scalar)
        }
        TyKind::Uint(uint) => {
            let it = u128::from_le_bytes(pad16(memory, IsSigned::No));
            let size = uint.bit_width().map(Size::from_bits).unwrap_or(data_layout.pointer_size());
            let scalar = ScalarInt::try_from_uint(it, size).unwrap();
            ValTreeKind::Leaf(scalar)
        }
        TyKind::Float(float) => {
            let scalar = match float {
                rustc_ast_ir::FloatTy::F16 => {
                    ScalarInt::from(u16::from_le_bytes(memory.try_into().unwrap()))
                }
                rustc_ast_ir::FloatTy::F32 => {
                    ScalarInt::from(u32::from_le_bytes(memory.try_into().unwrap()))
                }
                rustc_ast_ir::FloatTy::F64 => {
                    ScalarInt::from(u64::from_le_bytes(memory.try_into().unwrap()))
                }
                rustc_ast_ir::FloatTy::F128 => {
                    ScalarInt::from(u128::from_le_bytes(memory.try_into().unwrap()))
                }
            };
            ValTreeKind::Leaf(scalar)
        }
        TyKind::Ref(_, t, _) => match t.kind() {
            TyKind::Str => {
                let addr = usize::from_le_bytes(memory[0..memory.len() / 2].try_into().unwrap());
                let size = usize::from_le_bytes(memory[memory.len() / 2..].try_into().unwrap());
                let Some(bytes) = memory_map.get(addr, size) else {
                    return Const::error(interner);
                };
                let u8_values = &interner.default_types().consts.u8_values;
                ValTreeKind::Branch(Consts::new_from_iter(
                    bytes.iter().map(|&byte| u8_values[usize::from(byte)]),
                ))
            }
            TyKind::Slice(ty) => {
                let addr = usize::from_le_bytes(memory[0..memory.len() / 2].try_into().unwrap());
                let count = usize::from_le_bytes(memory[memory.len() / 2..].try_into().unwrap());
                let Ok(layout) = interner.db.layout_of_ty(ty.store(), param_env.store()) else {
                    return Const::error(interner);
                };
                let size_one = layout.size.bytes_usize();
                let Some(bytes) = memory_map.get(addr, size_one * count) else {
                    return Const::error(interner);
                };
                let expected_len = count * size_one;
                if bytes.len() < expected_len {
                    never!(
                        "Memory map size is too small. Expected {expected_len}, got {}",
                        bytes.len(),
                    );
                    return Const::error(interner);
                }
                let items = bytes
                    .chunks_exact(size_one)
                    .take(count)
                    .map(|bytes| allocation_to_const(interner, ty, bytes, memory_map, param_env));
                ValTreeKind::Branch(Consts::new_from_iter(items))
            }
            TyKind::Dynamic(_, _) => {
                let addr = usize::from_le_bytes(memory[0..memory.len() / 2].try_into().unwrap());
                let ty_id = usize::from_le_bytes(memory[memory.len() / 2..].try_into().unwrap());
                let Ok(t) = memory_map.vtable_ty(ty_id) else {
                    return Const::error(interner);
                };
                let Ok(layout) = interner.db.layout_of_ty(t.store(), param_env.store()) else {
                    return Const::error(interner);
                };
                let size = layout.size.bytes_usize();
                let Some(bytes) = memory_map.get(addr, size) else {
                    return Const::error(interner);
                };
                return allocation_to_const(interner, t, bytes, memory_map, param_env);
            }
            TyKind::Adt(..) if memory.len() == 2 * size_of::<usize>() => {
                // FIXME: Unsized ADT.
                return Const::error(interner);
            }
            _ => {
                let addr = usize::from_le_bytes(match memory.try_into() {
                    Ok(b) => b,
                    Err(_) => {
                        never!(
                            "tried rendering ty {:?} in const ref with incorrect byte count {}",
                            t,
                            memory.len()
                        );
                        return Const::error(interner);
                    }
                });
                let Ok(layout) = interner.db.layout_of_ty(t.store(), param_env.store()) else {
                    return Const::error(interner);
                };
                let size = layout.size.bytes_usize();
                let Some(bytes) = memory_map.get(addr, size) else {
                    return Const::error(interner);
                };
                return allocation_to_const(interner, t, bytes, memory_map, param_env);
            }
        },
        TyKind::Tuple(tys) => {
            let Ok(layout) = interner.db.layout_of_ty(ty.store(), param_env.store()) else {
                return Const::error(interner);
            };
            let items = tys.iter().enumerate().map(|(id, ty)| {
                let offset = layout.fields.offset(id).bytes_usize();
                let Ok(layout) = interner.db.layout_of_ty(ty.store(), param_env.store()) else {
                    return Const::error(interner);
                };
                let size = layout.size.bytes_usize();
                allocation_to_const(
                    interner,
                    ty,
                    &memory[offset..offset + size],
                    memory_map,
                    param_env,
                )
            });
            ValTreeKind::Branch(Consts::new_from_iter(items))
        }
        TyKind::Adt(..) => {
            // FIXME: This requires `adt_const_params`.
            return Const::error(interner);
        }
        TyKind::FnDef(..) => {
            // FIXME: Fn items.
            return Const::error(interner);
        }
        TyKind::FnPtr(_, _) | TyKind::RawPtr(_, _) => {
            let it = u128::from_le_bytes(pad16(memory, IsSigned::No));
            // FIXME: Unsized pointers.
            let scalar = ScalarInt::try_from_uint(it, data_layout.pointer_size()).unwrap();
            ValTreeKind::Leaf(scalar)
        }
        TyKind::Array(ty, len) => {
            let Some(len) = try_const_usize(interner.db, len) else {
                return Const::error(interner);
            };
            let Ok(layout) = interner.db.layout_of_ty(ty.store(), param_env.store()) else {
                return Const::error(interner);
            };
            let size_one = layout.size.bytes_usize();
            let items = memory
                .chunks_exact(size_one)
                .take(len as usize)
                .map(|bytes| allocation_to_const(interner, ty, bytes, memory_map, param_env));
            ValTreeKind::Branch(Consts::new_from_iter(items))
        }
        TyKind::Never => return Const::error(interner),
        // FIXME:
        TyKind::Closure(_, _)
        | TyKind::Coroutine(_, _)
        | TyKind::CoroutineWitness(_, _)
        | TyKind::CoroutineClosure(_, _)
        | TyKind::UnsafeBinder(_) => return Const::error(interner),
        // The below arms are unreachable, since const eval will bail out before here.
        TyKind::Foreign(_) => return Const::error(interner),
        TyKind::Pat(_, _) => return Const::error(interner),
        TyKind::Error(..)
        | TyKind::Placeholder(_)
        | TyKind::Alias(..)
        | TyKind::Param(_)
        | TyKind::Bound(_, _)
        | TyKind::Infer(_) => return Const::error(interner),
        // The below arms are unreachable, since we handled them in ref case.
        TyKind::Slice(_) | TyKind::Str | TyKind::Dynamic(_, _) => {
            return Const::error(interner);
        }
    };
    Const::new_valtree(interner, ty, valtree)
}

impl<'db> std::ops::Deref for Allocation<'db> {
    type Target = AllocationData<'db>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        let inner = &self.interned.0;
        unsafe { std::mem::transmute::<&AllocationData<'static>, &AllocationData<'db>>(inner) }
    }
}

// SAFETY: manual impl is required in order to handle interned type
unsafe impl<'db, V: WorldExposer> GenericTypeVisitable<V> for Allocation<'db> {
    fn generic_visit_with(&self, visitor: &mut V) {
        if visitor.on_interned(self.interned).is_continue() {
            (**self).generic_visit_with(visitor);
        }
    }
}

impl fmt::Debug for Allocation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let AllocationData { ty, memory, memory_map } = &**self;
        f.debug_struct("Allocation")
            .field("ty", ty)
            .field("memory", memory)
            .field("memory_map", memory_map)
            .finish()
    }
}

#[derive(PartialEq, Eq, Hash, GenericTypeVisitable)]
pub(super) struct AllocationInterned(AllocationData<'static>);

#[derive(Debug, PartialEq, Eq, GenericTypeVisitable)]
pub struct AllocationData<'db> {
    pub ty: Ty<'db>,
    pub memory: Box<[u8]>,
    pub memory_map: MemoryMap<'db>,
}

impl<'db> Hash for AllocationData<'db> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let Self { ty, memory, memory_map: _ } = self;
        ty.hash(state);
        memory.hash(state);
    }
}

impl_internable!(gc; AllocationInterned);
impl_stored_interned!(AllocationInterned, Allocation, StoredAllocation);
impl_gc_visit!(AllocationInterned);
