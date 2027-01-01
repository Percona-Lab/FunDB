//! Finds libfdb_c: in FDB_LIB_DIR, or where the build of the repository puts it.

use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=FDB_LIB_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-lib=dylib=fdb_c");
    let dir = env::var_os("FDB_LIB_DIR").map(PathBuf::from).or_else(|| {
        let root =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR")?).join("../../../build/fdb/dist/lib");
        root.canonicalize().ok()
    });
    if let Some(dir) = dir {
        println!("cargo:rustc-link-search=native={}", dir.display());
        // For the tests and examples here. Programs elsewhere read DEP_FDB_C_LIB in their build script.
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
        println!("cargo:lib={}", dir.display());
    }
}
