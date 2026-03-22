//! `relit` - Regular expression literals for Rust.
//! 
//! The [`re!("...")`][re] macro parses its string literal argument and
//! validates it at compile time. At runtime, this regular expression is compiled
//! into a [`regex::Regex`] lazily, and stored in a global variable for re-use.
//!
//! Calls to the macro with equivalent regular expressions, such as
//! `re!("[a-z]{1,}")` and `re!("[a-z]+")`, may be merged into a single regular
//! expression, but when and how this happens is not guaranteed. As such, the
//! value of [`regex::Regex::as_str()`] is not deterministic.
//!
//! ```
//! use std::ptr;
//! use relit::re;
//! 
//! assert!(re!("^[a-z]+$").is_match("foobar"));
//! assert!(!re!("^[a-z]+$").is_match("var0"));
//! 
//! assert!(ptr::eq(re!("[a-z]{1,}"), re!("[a-z]+")));
//! ```

use std::collections::HashSet;
use std::fmt::Write;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::LazyLock;
use std::sync::Mutex;

use proc_macro::Delimiter;
use proc_macro::Group;
use proc_macro::Ident;
use proc_macro::Literal;
use proc_macro::Punct;
use proc_macro::Spacing;
use proc_macro::Span;
use proc_macro::TokenStream;
use proc_macro::TokenTree;
use regex_syntax::hir::Class;
use regex_syntax::hir::Hir;
use regex_syntax::hir::HirKind;
use regex_syntax::Parser;
use sha2::Digest;
use sha2::Sha256;

/// A [regex::Regex] expression literal.
/// 
/// The `re!("...")` macro parses a string literal as a regular expression,
/// validates it at compile-time, and returns the corresponding regular
/// expression.
/// 
/// See the [crate-level documentation][self] for more information.
#[proc_macro]
#[allow(clippy::vec_init_then_push)]
pub fn re(input: TokenStream) -> TokenStream {
  let Some(pattern) = single_string(input) else {
    panic!("expected a single string literal")
  };

  let mut parser = Parser::new();
  let hir = match parser.parse(&pattern) {
    Ok(hir) => hir,
    Err(e) => panic!("{e}"),
  };

  let mut hasher = ShaHasher(Sha256::default());
  hash_hir(&mut hasher, &hir);
  env!("CARGO_PKG_VERSION").hash(&mut hasher);

  let mut symbol = "_relit_".to_string();
  for b in hasher.0.finalize() {
    let _ = write!(&mut symbol, "{:02x}", b);
  }


  // Want to generate the following output:
  //
  // ```
  // {
  //   extern crate std;
  //   extern crate regex;
  //
  //   #[allow(unsafe_code)]
  //   extern "Rust" {
  //     #[unsafe(no_mangle)]
  //     static std::sync::OnceLock<regex::Regex> $symbol;
  //   }
  //
  //   #[allow(unsafe_code)]
  //   let re = unsafe {
  //     std::arch::asm!(r"
  //       .pushsection .bss
  //       .align 8
  //       .weak $symbol
  //       $symbol:
  //       .space {}
  //       .popsection
  //     ", const std::mem::size_of::<std::sync::OnceLock<regex::Regex>>());
  //     &symbol
  //   };
  //   re.get_or_init(|| regex::Regex::new($pattern).unwrap())
  // }
  // ```

  Stream::default()
    .block(|block| {
      block.push(["extern", "crate", "std", ";"]);
      block.push(["extern", "crate", "regex", ";"]);

      block.attr(|attr| {
        attr
          .push(["allow"])
          .call([Stream::default().push(["unsafe_code"])]);
      });

      block.push(["extern"]);
      block.str("Rust");

      block.block(|block| {
        block.attr(|attr| {
          attr
            .push(["unsafe"])
            .call([Stream::default().push(["no_mangle"])]);
        });
        block.push(["static", &symbol, ":"]);
        block.path(["std", "sync", "OnceLock"]);
        block.push(["<"]);
        block.path(["regex", "Regex"]);
        block.push([">"]);
        block.push([";"]);
      });

      block.attr(|attr| {
        attr
          .push(["allow"])
          .call([Stream::default().push(["unsafe_code"])]);
      });
      block.push(["let", "re", "=", "unsafe"]);
      block.block(|block| {
        // This makes (reasonably) sure that we do not generate the symbol for
        // a particular pattern more than once, at least per crate/cgu.
        //
        // This is necessary to avoid the potential for linker errors. LLVM
        // does not tolerate the same symbol being defined twice in the same
        // module, even if that symbol is weak. Weak symbols can only be
        // duplicated across modules.
        //
        // So long as at least one module defines the symbol, we're all good.
        static HAVE_DEFINITION: LazyLock<Mutex<HashSet<String>>> =
            LazyLock::new(Mutex::default);

        if HAVE_DEFINITION.lock().unwrap().insert(symbol.clone()) {
          block
            .path(["std", "arch", "asm"])
            .push(["!"])
            .call([
              Stream::default().str(&format!(
                r"
        .pushsection .bss
        .align 8
        .weak {symbol}
        {symbol}:
        .space {{}}
        .popsection
    "
              )),
              Stream::default()
                .push(["const"])
                .path(["std", "mem", "size_of"])
                .push(["::", "<"])
                .path(["std", "sync", "OnceLock"])
                .push(["<"])
                .path(["regex", "Regex"])
                .push([">", ">"])
                .call([]),
            ])
            .push([";"]);
        }
        block.push(["&", &symbol]);
      });
      block.push([";"]);

      block
        .push(["re", ".", "get_or_init"])
        .call([Stream::default()
          .push(["||"])
          .path(["regex", "Regex", "new"])
          .call([Stream::default().str(&pattern)])
          .push([".", "unwrap"])
          .call([])]);
    })
    .into()
}

fn single_string(input: TokenStream) -> Option<String> {
  let mut iter = input.into_iter();
  let first = iter.next()?;
  if iter.next().is_some() {
    return None;
  }

  let lit = litrs::StringLit::try_from(first).ok()?;
  Some(lit.into_value().to_owned())
}

fn hash_hir(hasher: &mut impl Hasher, hir: &Hir) {
  match hir.kind() {
    HirKind::Empty => hasher.write_u8(0),
    HirKind::Literal(literal) => {
      hasher.write_u8(1);
      literal.0.hash(hasher);
    }
    HirKind::Class(Class::Unicode(class)) => {
      hasher.write_u8(2);
      hasher.write_u8(0);
      hasher.write_usize(class.ranges().len());
      for range in class.ranges() {
        range.start().hash(hasher);
        range.end().hash(hasher);
      }
    }
    HirKind::Class(Class::Bytes(class)) => {
      hasher.write_u8(2);
      hasher.write_u8(1);
      hasher.write_usize(class.ranges().len());
      for range in class.ranges() {
        range.start().hash(hasher);
        range.end().hash(hasher);
      }
    }
    HirKind::Look(look) => {
      hasher.write_u8(3);
      look.as_repr().hash(hasher);
    }
    HirKind::Repetition(rep) => {
      hasher.write_u8(4);
      rep.min.hash(hasher);
      rep.max.hash(hasher);
      rep.greedy.hash(hasher);
      hash_hir(hasher, &rep.sub);
    }
    HirKind::Capture(cap) => {
      hasher.write_u8(5);
      cap.index.hash(hasher);
      cap.name.hash(hasher);
      hash_hir(hasher, &cap.sub);
    }
    HirKind::Concat(hirs) => {
      hasher.write_u8(6);
      hasher.write_usize(hirs.len());
      for hir in hirs {
        hash_hir(hasher, hir)
      }
    }
    HirKind::Alternation(hirs) => {
      hasher.write_u8(7);
      hasher.write_usize(hirs.len());
      for hir in hirs {
        hash_hir(hasher, hir)
      }
    }
  }
}

#[derive(Default)]
struct Stream(Vec<TokenTree>);

impl Stream {
  fn push(
    &mut self,
    names: impl IntoIterator<Item = impl AsRef<str>>,
  ) -> &mut Self {
    for name in names {
      let mut name = name.as_ref();
      let first = name.chars().next().unwrap();
      if first.is_alphabetic() || first == '_' {
        self.0.push(Ident::new(name, Span::call_site()).into());
        continue;
      }

      while let Some(c) = name.chars().next() {
        name = &name[c.len_utf8()..];
        self.0.push(
          Punct::new(
            c,
            if name.is_empty() { Spacing::Alone } else { Spacing::Joint },
          )
          .into(),
        );
      }
    }
    self
  }

  fn str(&mut self, value: &str) -> &mut Self {
    self.0.push(Literal::string(value).into());
    self
  }

  fn path(
    &mut self,
    path: impl IntoIterator<Item = impl AsRef<str>>,
  ) -> &mut Self {
    for (i, name) in path.into_iter().enumerate() {
      if i > 0 {
        self.push(["::"]);
      }
      self.push([name.as_ref()]);
    }
    self
  }

  fn call<'a>(
    &mut self,
    args: impl IntoIterator<Item = &'a mut Stream>,
  ) -> &mut Self {
    self.0.push(
      Group::new(
        Delimiter::Parenthesis,
        args
          .into_iter()
          .enumerate()
          .flat_map(|(i, arg)| {
            let comma = if i == 0 {
              vec![]
            } else {
              vec![TokenTree::from(Punct::new(',', Spacing::Alone))]
            };
            comma.into_iter().chain(arg.0.drain(..))
          })
          .collect(),
      )
      .into(),
    );
    self
  }

  fn block<R>(&mut self, body: impl FnOnce(&mut Stream) -> R) -> &mut Self {
    let mut s = Stream::default();
    body(&mut s);

    self.0.push(Group::new(Delimiter::Brace, s.into()).into());
    self
  }

  fn attr<R>(&mut self, body: impl FnOnce(&mut Stream) -> R) -> &mut Self {
    let mut s = Stream::default();
    body(&mut s);

    self.push(["#"]);
    self.0.push(Group::new(Delimiter::Bracket, s.into()).into());
    self
  }
}

impl From<Stream> for TokenStream {
  fn from(mut value: Stream) -> Self {
    (&mut value).into()
  }
}

impl From<&mut Stream> for TokenStream {
  fn from(value: &mut Stream) -> Self {
    value.0.drain(..).collect()
  }
}

struct ShaHasher(sha2::Sha256);

impl Hasher for ShaHasher {
  fn finish(&self) -> u64 {
    unreachable!()
  }

  fn write(&mut self, bytes: &[u8]) {
    self.0.update(bytes);
  }
}
