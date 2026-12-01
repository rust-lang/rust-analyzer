use proc_macro::{Delimiter, Group, Literal, Span, TokenStream, TokenTree};

#[proc_macro]
pub fn file_path(tokens: TokenStream) -> TokenStream {
    let span = find_span(tokens).expect("malformed `file_path!()` call, expected a token");
    // `local_file()` should not be embedded in the output of the macro, but we only do it for testing so it's fine.
    let path = span.local_file().and_then(|file_path| {
        std::env::current_dir().ok()?.join(file_path).into_os_string().into_string().ok()
    });
    match path {
        Some(path) => {
            let mut result = "::std::option::Option::Some".parse::<TokenStream>().unwrap();
            result.extend([TokenTree::Group(Group::new(
                Delimiter::Parenthesis,
                TokenStream::from_iter([TokenTree::Literal(Literal::string(&path))]),
            ))]);
            result
        }
        None => "::std::option::Option::None".parse().unwrap(),
    }
}

fn find_span(tokens: TokenStream) -> Option<Span> {
    tokens.into_iter().find_map(|token| match token {
        TokenTree::Group(it) => {
            if it.delimiter() == Delimiter::None {
                find_span(it.stream())
            } else {
                Some(it.span())
            }
        }
        TokenTree::Ident(it) => Some(it.span()),
        TokenTree::Punct(it) => Some(it.span()),
        TokenTree::Literal(it) => Some(it.span()),
    })
}
