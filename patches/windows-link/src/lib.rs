//! Patched copy of `windows-link` 0.2.1.
//!
//! Upstream links every function with `kind = "raw-dylib"`. On
//! x86_64-pc-windows-gnu, rustc builds those import stubs with dlltool, and
//! GNU ld then interleaves them with the mingw import libraries for the same
//! DLLs (e.g. kernel32). Some import-table slots, such as GetCurrentThreadId,
//! are never bound, and the program jumps into `.idata` before `main` runs.
//! On that target we link against `windows.0.52.0` instead, the binutils
//! import library from `windows_x86_64_gnu` that `windows-targets` 0.52
//! already uses. All other targets keep upstream behaviour.
#![no_std]

#[cfg(all(target_arch = "x86_64", target_env = "gnu", not(target_abi = "llvm")))]
#[doc(hidden)]
pub use windows_x86_64_gnu as _gnu_import_lib;

/// Defines an external function to import.
#[cfg(all(windows, target_arch = "x86"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(all(windows, target_arch = "x86_64", target_env = "gnu", not(target_abi = "llvm")))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = "windows.0.52.0", kind = "dylib")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(all(windows, not(target_arch = "x86"), not(all(target_arch = "x86_64", target_env = "gnu", not(target_abi = "llvm")))))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(not(windows))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        extern $abi {
            pub fn $($function)*;
        }
    )
}
