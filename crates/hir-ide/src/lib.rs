//! The final bits of analysis; Display, extra diagnostics, and tests.

#![cfg_attr(feature = "in-rust-tree", feature(rustc_private))]
// It's useful to refer to code that is private in doc comments.
#![allow(rustdoc::private_intra_doc_links)]

extern crate ra_ap_rustc_abi as rustc_abi;
extern crate ra_ap_rustc_ast_ir as rustc_ast_ir;
extern crate ra_ap_rustc_pattern_analysis as rustc_pattern_analysis;
extern crate ra_ap_rustc_type_ir as rustc_type_ir;

pub mod diagnostics;
pub mod display;
mod impl_db_macro;
pub mod mir_pretty;

#[doc(hidden)]
pub mod __private {
    pub use base_db;
    pub use hir_analysis;
    pub use hir_def;
    pub use hir_mir;
    pub use hir_ty;
    pub use salsa;
    pub use std;
}

#[cfg(test)]
mod test_db;
#[cfg(test)]
mod tests;

use hir_def::ModuleId;
use hir_ty::{db::HirDatabase, next_solver::Const};
use syntax::ast::{ConstArg, make};

pub use hir_analysis::dyn_compatibility;
pub use hir_mir::{ComplexMemoryMap, MemoryMap, allocation, consteval, mir};
pub use hir_ty::*;

use crate::display::HirDisplay;

pub fn known_const_to_ast<'db>(
    konst: Const<'db>,
    db: &'db dyn HirDatabase,
    target_module: ModuleId,
) -> Option<ConstArg> {
    Some(make::expr_const_value(
        &konst.display_source_code(db, target_module, true).unwrap_or_else(|_| "_".to_owned()),
    ))
}

/// # Safety
///
/// This cannot be called if there are some not-yet-recorded type values. Generally, if you have a mutable
/// reference to the database, and there are no other database - then you can call this safely, but you
/// also need to make sure to maintain the mutable reference while this is running.
pub unsafe fn collect_ty_garbage() {
    let mut gc = intern::GarbageCollector::default();

    hir_ty::next_solver::interner::add_gc_types(&mut gc);
    hir_mir::add_gc_types(&mut gc);

    // SAFETY:
    //  - By our precondition, there are no unrecorded types.
    //  - We implement `GcInternedVisit` and `GcInternedSliceVisit` correctly for all types.
    //  - We added all storages (FIXME: it's too easy to forget to add a new storage here).
    unsafe { gc.collect() };
}
