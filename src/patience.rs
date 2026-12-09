//! A test's wait for a state, which a clock may bound but never decides:
//! `spyc_jar::patience`, the one copy, which spyc's dev-dependency on
//! spyc-jar turns on (`test-support`). The library's tests reach it as
//! `crate::patience`, and an integration test includes this file with
//! `#[path = "../src/patience.rs"] mod patience;`.

pub use spyc_jar::patience::*;
