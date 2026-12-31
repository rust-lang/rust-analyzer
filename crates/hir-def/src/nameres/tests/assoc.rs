use expect_test::{Expect, expect};
use itertools::Itertools;
use span::Edition;
use test_fixture::WithFixture;

use crate::{
    ModuleDefId,
    nameres::{
        assoc::{ImplItems, TraitItems},
        crate_def_map,
    },
    signatures::TraitSignature,
    test_db::TestDB,
};

fn check(#[rust_analyzer::rust_fixture] ra_fixture: &str, expect: Expect) {
    let db = TestDB::with_files(ra_fixture);
    let krate = db.fetch_test_crate();
    let def_map = crate_def_map(&db, krate);
    let traits = def_map
        .modules()
        .flat_map(|(_, module)| {
            module
                .scope
                .declarations()
                .filter_map(|it| if let ModuleDefId::TraitId(it) = it { Some(it) } else { None })
        })
        .map(|trait_| {
            let name =
                TraitSignature::of(&db, trait_).name.display(&db, Edition::CURRENT).to_string();
            (name, &TraitItems::query_with_diagnostics(&db, trait_).0.items)
        });
    let impls = def_map
        .modules()
        .flat_map(|(_, module)| module.scope.impls())
        .map(|impl_| ("impl".to_owned(), &ImplItems::of(&db, impl_).0.items));

    let actual = traits
        .chain(impls)
        .format_with("\n\n", |(description, items), fmt| {
            fmt(&description)?;
            fmt(&"\n")?;
            for (name, _) in items {
                fmt(&format_args!(" - {}\n", name.display(&db, Edition::CURRENT)))?;
            }
            Ok(())
        })
        .to_string();
    expect.assert_eq(&actual);
}

#[test]
fn macro_attr_assoc_items() {
    check(
        r#"
macro_rules! m {
    attr() (
        $item:item
    ) => {
        $item
        fn new() {}
    };
}

impl () {
    #[m]
    fn foo() {}
}

trait Trait {
    #[m]
    fn foo() {}
}
    "#,
        expect![[r#"
            Trait
             - foo
             - new


            impl
             - foo
             - new
        "#]],
    );
}
