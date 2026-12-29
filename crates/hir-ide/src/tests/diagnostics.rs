use super::{check, check_no_mismatches};

#[test]
fn function_return_type_mismatch_1() {
    check(
        r#"
fn test() -> &'static str {
    5
  //^ expected &'static str, got i32
}
"#,
    );
}

#[test]
fn function_return_type_mismatch_2() {
    check(
        r#"
fn test(x: bool) -> &'static str {
    if x {
        return 1;
             //^ expected &'static str, got i32
    }
    "ok"
}
"#,
    );
}

#[test]
fn function_return_type_mismatch_3() {
    check(
        r#"
fn test(x: bool) -> &'static str {
    if x {
        return "ok";
    }
    1
  //^ expected &'static str, got i32
}
"#,
    );
}

#[test]
fn function_return_type_mismatch_4() {
    check(
        r#"
fn test(x: bool) -> &'static str {
    if x {
        "ok"
    } else {
        1
      //^ expected &'static str, got i32
    }
}
"#,
    );
}

#[test]
fn function_return_type_mismatch_5() {
    check(
        r#"
fn test(x: bool) -> &'static str {
    if x {
        1
      //^ expected &'static str, got i32
    } else {
        "ok"
    }
}
"#,
    );
}

#[test]
fn non_unit_block_expr_stmt_no_semi() {
    check(
        r#"
fn test(x: bool) {
    if x {
        "notok"
      //^^^^^^^ expected (), got &'static str
    } else {
        "ok"
      //^^^^ expected (), got &'static str
    }
    match x { true => true, false => 0 }
                                   //^ expected bool, got i32
    ()
}
"#,
    );
}

#[test]
fn no_mismatches_on_atpit() {
    check_no_mismatches(
        r#"
//- minicore: option, sized
#![feature(impl_trait_in_assoc_type)]

trait WrappedAssoc {
    type Assoc;
    fn do_thing(&self) -> Option<Self::Assoc>;
}

struct Foo;
impl WrappedAssoc for Foo {
    type Assoc = impl Sized;

    fn do_thing(&self) -> Option<Self::Assoc> {
        Some(())
    }
}
"#,
    );
    check_no_mismatches(
        r#"
//- minicore: option, sized
#![feature(impl_trait_in_assoc_type)]

trait Trait {
    type Assoc;
    const DEFINE: Option<Self::Assoc>;
}

impl Trait for () {
    type Assoc = impl Sized;
    const DEFINE: Option<Self::Assoc> = Option::Some(());
}
"#,
    );
}

#[test]
fn no_mismatches_with_unresolved_projections() {
    check_no_mismatches(
        r#"
// `Thing` is `{unknown}`
fn create() -> Option<(i32, Thing)> {
    Some((69420, Thing))
}

fn consume() -> Option<()> {
    let (number, thing) = create()?;
    Some(())
}
"#,
    );
}

#[test]
fn no_mismatches_after_unresolved_value_was_constrained() {
    check_no_mismatches(
        r#"
fn main() {
    let x = unresolved();
    let _: () = x;
    let _: i32 = x;
}
"#,
    );
    check_no_mismatches(
        r#"
fn main() {
    let mut x = unresolved();
    let mut y = 42_u32;
    y = x;
    x = false;
}
"#,
    );
    // The error goes through coercions.
    check_no_mismatches(
        r#"
fn same<T>(v: T) -> T { v }

fn main() {
    let x = unresolved();
    let _: () = x;
    [0, x];
    [x, 0];
    let y = { x };
    let _: i32 = y;
    let y = if true { x } else { x };
    let _: i32 = y;
    let y = same(x);
    let _: i32 = y;
}
"#,
    );
    // The error is nested inside other types, and goes through a coercion.
    check_no_mismatches(
        r#"
struct Token { id: u32 }

fn take(_: &u64) {}
fn take_other(_: &u8) {}

fn main() {
    let mut id = unresolved();
    take(&id);
    take_other(&mut id);
    Token { id };
}
"#,
    );
    // The error is nested inside other types, and we have already inferred a primitive type for it.
    check_no_mismatches(
        r#"
//- minicore: iterator, option
struct Wrapper<T>(T);
impl<T> Wrapper<T> {
    fn get(self) -> T { self.0 }
}

fn take(_: &u32) {}

fn main() {
    let x = unresolved();
    take(&x);
    let (y, _) = (x, 0);
    let _: i32 = y;
    let _: i32 = Wrapper(x).get();
    let mut y = None;
    y = Some(x);
    let _: Option<i32> = y;
    for y in [x, x] {
        let _: i32 = y;
    }
}
"#,
    );
    // The error goes through the trait solver.
    check_no_mismatches(
        r#"
trait Trait { type Assoc; }
struct S<T>(T);
impl<T> Trait for S<T> { type Assoc = T; }

fn project<T: Trait>(_: T) -> T::Assoc { loop {} }

fn main() {
    let x = unresolved();
    let y = project(S(x));
    let _: () = x;
    let _: i32 = y;
}
"#,
    );
    check_no_mismatches(
        r#"
//- minicore: iterator
struct Iter<T>(T);
impl<T> Iterator for Iter<T> { type Item = T; }

fn main() {
    let x = unresolved();
    for y in Iter(x) {
        let _: () = y;
    }
    let _: i32 = x;
}
"#,
    );
    check_no_mismatches(
        r#"
fn foo(x: Unresolved) {
    let _: () = x;
    let _: i32 = x;
}
"#,
    );
}

#[test]
fn no_mismatches_with_results_of_unresolved_value() {
    check_no_mismatches(
        r#"
//- minicore: add, builtin_impls, deref, index, slice, range, iterator, option
struct S { f: u8 }
impl S {
    fn method(&self) -> u8 { self.f }
}
fn take(_: &S) {}

fn main(arr: &[u8]) {
    let x = unresolved();
    take(&x);
    let _: i32 = x.f;
    let _: i32 = x.method();

    let x = unresolved();
    let _: &u8 = x;
    let _: i32 = *x;
    let _: i32 = *x as u8;
    let _: i32 = *x + 1;
    let _: i32 = 1 + *x;

    let x = unresolved();
    let _: usize = x;
    let _: i32 = arr[x..];

    let x = unresolved();
    let _: fn() -> u8 = x;
    let _: i32 = x();
}
"#,
    );
    // The type of the literal comes from the error.
    check_no_mismatches(
        r#"
fn main() {
    let x = unresolved();
    let y = if true { 0 } else { x };
    let _: u32 = y;
    let _: u64 = y;
}
"#,
    );
    // The error is destructured.
    check_no_mismatches(
        r#"
//- minicore: option
enum E { A(u8), B }
struct S(u8, u8);

fn main() {
    let x = unresolved();
    let _: Option<E> = x;
    match x {
        Some(S(1, _)) => {}
        Some(E::B) => {}
        _ => {}
    }

    let x = unresolved();
    let _: (u8, E) = x;
    let (a, b) = x;
    let _: i32 = a;
    let _: i32 = b;
}
"#,
    );
}

#[test]
fn unresolved_value_assigned_to_itself() {
    check_no_mismatches(
        r#"
//- minicore: option
fn main() {
    let mut x = unresolved();
    x = Some(x);
    x = [x];
    x = &x;

    let mut f = unresolved();
    f = |y| f(y);
}
"#,
    );
}

#[test]
fn genuine_mismatches_are_kept_next_to_unresolved_values() {
    check(
        r#"
fn main() {
    let x = unresolved();
    let _: () = x;
    let _: i32 = x;
    let _: i32 = ();
              // ^^ expected i32, got ()
}

fn assigned() {
    let x = unresolved();
    let mut y = 42_u32;
    y = x;
    let _: i32 = y;
              // ^ expected i32, got u32
}

fn other_element() {
    let x = unresolved();
    let (_, y) = (x, 42_u32);
    let _: i32 = y;
              // ^ expected i32, got u32
}
"#,
    );
}

#[test]
fn method_call_on_field() {
    check(
        r#"
struct S {
    field: fn(f32) -> u32,
    field2: u32
}

fn main() {
    let s = S { field: |_| 0, field2: 0 };
    s.field(0);
         // ^ expected f32, got i32
 // ^^^^^^^^^^ type: u32
    s.field2(0);
          // ^ type: i32
 // ^^^^^^^^^^^ type: {unknown}
    s.not_a_field(0);
               // ^ type: i32
 // ^^^^^^^^^^^^^^^^ type: {unknown}
}
"#,
    );
}

#[test]
fn method_call_on_assoc() {
    check(
        r#"
struct S;

impl S {
    fn not_a_method() -> f32 { 0.0 }
    fn not_a_method2(this: Self, param: f32) -> Self { this }
    fn not_a_method3(param: f32) -> Self { S }
}

fn main() {
    S.not_a_method(0);
 // ^^^^^^^^^^^^^^^^^ type: f32
    S.not_a_method2(0);
                 // ^ expected f32, got i32
 // ^^^^^^^^^^^^^^^^^^ type: S
    S.not_a_method3(0);
 // ^^^^^^^^^^^^^^^^^^ type: S
}
"#,
    );
}

#[test]
fn assoc_item_ref_without_generics() {
    check_no_mismatches(
        r#"
//- minicore: derive, clone
pub struct Marker;

trait AssocTrait {
    type AssocItem;
}

struct Foo<T>(T);

impl<T> AssocTrait for Foo<T> {
    type AssocItem = T;
}

#[derive(Clone)]
pub struct Holder(&'static <Foo<Marker> as AssocTrait>::AssocItem);


pub fn clone_holder(holder: &Holder) -> Holder {
    holder.clone()
}
"#,
    );
}
