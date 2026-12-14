//! The built-in functions of spec section 3.4, except `@Each`, which needs the
//! evaluator and lives there.

use crate::value::Value;

/// Calls the built-in `name` (without `@`) on evaluated arguments. `None` means
/// `name` is not a built-in.
pub fn call_builtin(_name: &str, _args: &[Value]) -> Option<Value> {
    // shortcut: no built-ins yet; #268 implements the table in spec section 3.4.
    None
}
