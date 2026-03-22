`relit` - Regular expression literals for Rust.
---

The `re!("...")` macro parses its string literal argument and
validates it at compile time. At runtime, this regular expression is compiled
into a `regex::Regex` lazily, and stored in a global variable for re-use.

Calls to the macro with equivalent regular expressions, such as
`re!("[a-z]{1,}")` and `re!("[a-z]+")`, may be merged into a single regular
expression, but when and how this happens is not guaranteed. As such, the
value of `regex::Regex::as_str()` is not deterministic.

```rust
use std::ptr;
use relit::re;

assert!(re!("^[a-z]+$").is_match("foobar"));
assert!(!re!("^[a-z]+$").is_match("var0"));

assert!(ptr::eq(re!("[a-z]{1,}"), re!("[a-z]+")));
```