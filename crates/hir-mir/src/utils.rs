//! Helper functions for working with def, which don't need to be a separate
//! query, but can't be computed directly from `*Data` (ie, which need a `db`).

use hir_def::{EnumId, EnumVariantId};
use hir_ty::{
    db::HirDatabase,
    layout::{Layout, RustcEnumVariantIdx, TagEncoding, VariantLayout},
};
use rustc_abi::TargetDataLayout;

use crate::mir::{IsSigned, pad16};

// Even though we clone `layout` in basically all cases, we still take it by reference, because the
// call sites usually have `Arc<Layout>`, which means they'd need to clone anyway.
pub fn detect_variant_from_bytes(
    layout: &Layout,
    db: &dyn HirDatabase,
    target_data_layout: &TargetDataLayout,
    b: &[u8],
    e: EnumId,
) -> Option<(EnumVariantId, VariantLayout)> {
    let (var_id, var_layout) = match &layout.variants {
        hir_def::layout::Variants::Empty => unreachable!(),
        hir_def::layout::Variants::Single { index } => {
            (e.enum_variants(db).variants[index.0].0, VariantLayout::from_layout(layout.clone()))
        }
        hir_def::layout::Variants::Multiple { tag, tag_encoding, variants, .. } => {
            let tag_size = tag.size(target_data_layout);
            let size = tag_size.bytes_usize();
            let offset = layout.fields.offset(0).bytes_usize(); // The only field on enum variants is the tag field
            let tag = i128::from_le_bytes(pad16(&b[offset..offset + size], IsSigned::No));
            match tag_encoding {
                TagEncoding::Direct => {
                    let (var_idx, layout) =
                        variants.iter_enumerated().find_map(|(var_idx, v)| {
                            let def = e.enum_variants(db).variants[var_idx.0].0;
                            (db.const_eval_discriminant(def) == Ok(tag)).then_some((def, v))
                        })?;
                    (var_idx, layout.clone())
                }
                TagEncoding::Niche { untagged_variant, niche_variants, niche_start } => {
                    // Compute the variant this niche value/"tag" corresponds to. With niche layout,
                    // discriminant (encoded in niche/tag) and variant index are the same.
                    let variants_start = niche_variants.start.0;
                    let variants_end = niche_variants.last.0;

                    // Match rustc's Sub, which uses overflowing_sub().
                    // https://github.com/rust-lang/rust/blob/e023590de407f417e0f3da675a372eca7acf60c6/compiler/rustc_const_eval/src/interpret/operator.rs#L256
                    let (variant_index_relative_val, _) =
                        (tag as u128).overflowing_sub(*niche_start);

                    let variant_index_relative = tag_size.truncate(variant_index_relative_val);
                    // Check if this is in the range that indicates an actual discriminant.
                    let variant =
                        if variant_index_relative <= (variants_end - variants_start) as u128 {
                            let variant_index_relative = usize::try_from(variant_index_relative)
                                .expect("we checked that this fits into a usize");
                            // Then computing the absolute variant idx should not overflow any more.
                            let variant_index = RustcEnumVariantIdx(
                                variants_start
                                    .checked_add(variant_index_relative)
                                    .expect("overflow computing absolute variant idx"),
                            );
                            assert!(variant_index.0 < variants.len());
                            if variant_index == *untagged_variant {
                                // The untagged variant can be in the niche range, but even then it
                                // is not a valid encoding.
                                return None;
                            }
                            variant_index
                        } else {
                            *untagged_variant
                        };
                    // Reading the discriminant of an uninhabited variant is UB. This is the basis for the
                    // `uninhabited_enum_branching` MIR pass. It also ensures consistency with
                    // `write_discriminant`.
                    if variants[variant].is_uninhabited() {
                        return None;
                    }
                    (e.enum_variants(db).variants[variant.0].0, variants[variant].clone())
                }
            }
        }
    };
    Some((var_id, var_layout))
}
