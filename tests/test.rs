use std::ptr;

use relit::re;

#[test]
fn matches() {
  assert!(re!("[a-z]+").is_match("foo"));
  assert!(ptr::eq(re!["[a-z]+"], re!["[a-z]+"]));
}