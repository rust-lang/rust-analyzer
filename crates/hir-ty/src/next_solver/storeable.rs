/// For technical reasons (TODO: clarify), we can't use some types in queries.
/// So we `store` them in our own interner (?). This is the trait that facilitates that storing.
pub trait Storeable {
    type Stored;
    fn store(self) -> Self::Stored;
}

macro_rules! impl_storeable {
    ($ty:ty, $stored_ty:ty) => {
        impl Storeable for $ty {
            type Stored = $stored_ty;
            fn store(self) -> Self::Stored {
                Self::Stored::new(self)
            }
        }
    };
}

impl_storeable!(crate::next_solver::TraitRef<'_>, crate::next_solver::StoredTraitRef);
impl_storeable!(crate::next_solver::PolyFnSig<'_>, crate::next_solver::StoredPolyFnSig);
impl_storeable!(crate::next_solver::GenericArg<'_>, crate::next_solver::StoredGenericArg);
impl_storeable!(crate::next_solver::AssocTypeRef<'_>, crate::next_solver::StoredAssocTypeRef);
