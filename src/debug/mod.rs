//! Debugging, through the Debug Adapter Protocol: breakpoints, stepping,
//! the call stack and variables, with GDB, LLDB, debugpy or Delve.

pub mod adapters;
pub mod client;
pub mod session;
