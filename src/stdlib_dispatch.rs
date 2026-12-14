//! Dispatcher glue between the interpreter and standard library functions.
//!
//! `MethodContext` is a placeholder for future per-call information (such as
//! the calling interpreter handle). Today it is empty so that the stdlib stays
//! free of cyclic dependencies on the interpreter.

#[derive(Default)]
pub struct MethodContext;

impl MethodContext {
    pub fn new() -> Self { Self }
}
