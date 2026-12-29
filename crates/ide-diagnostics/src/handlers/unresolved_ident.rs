use crate::{Diagnostic, DiagnosticCode, DiagnosticsContext};

// Diagnostic: unresolved-ident
//
// This diagnostic is triggered if an expr-position ident is invalid.
pub(crate) fn unresolved_ident(
    ctx: &DiagnosticsContext<'_, '_>,
    d: &hir::UnresolvedIdent,
) -> Diagnostic {
    let mut range =
        ctx.sema.diagnostics_display_range(d.node.map(|(node, _)| node.syntax_node_ptr()));
    if let Some(in_node_range) = d.node.value.1 {
        range.range = in_node_range + range.range.start();
    }
    Diagnostic::new(DiagnosticCode::RustcHardError("E0425"), "no such value in this scope", range)
}

#[cfg(test)]
mod tests {
    use crate::tests::check_diagnostics;

    #[test]
    fn feature() {
        check_diagnostics(
            r#"
//- minicore: fmt
fn main() {
    format_args!("{unresolved}");
                // ^^^^^^^^^^ error: no such value in this scope
}
"#,
        )
    }

    #[test]
    fn missing() {
        check_diagnostics(
            r#"
fn main() {
    let _ = x;
          //^ error: no such value in this scope
}
"#,
        );
    }

    #[test]
    fn present() {
        check_diagnostics(
            r#"
fn main() {
    let x = 5;
    let _ = x;
}
"#,
        );
    }

    #[test]
    fn unresolved_self_val() {
        check_diagnostics(
            r#"
fn main() {
    self.a;
  //^^^^ error: no such value in this scope
    let self:
         self =
            self;
          //^^^^ error: no such value in this scope
}
"#,
        );
    }

    #[test]
    fn no_other_diagnostics_about_unresolved_value() {
        check_diagnostics(
            r#"
//- minicore: deref, index, option, sized, unary_ops
struct S;
trait Trait {}
fn take(_: &S) {}
fn take_trait<T: Trait>(_: T) {}

fn main() {
    let x = unresolved();
         // ^^^^^^^^^^ error: no such value in this scope
    // We infer that `x` is `S` from this.
    take(&x);
    x.method();
    x.field;
    x();
    x[0];
    *x;
    -x;
    x as i32;
}

fn inferred_later() {
    let x = unresolved();
         // ^^^^^^^^^^ error: no such value in this scope
    take_trait(x);
    take(&x);
}

fn diverging() {
    let x = match unresolved() {
               // ^^^^^^^^^^ error: no such value in this scope
        Some(x) => x,
        None => return,
    };
    x.method();
}
"#,
        );
    }
}
