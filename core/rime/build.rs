fn main() {
    #[cfg(feature = "native")]
    {
        const SOURCE: &str = "src/native.cc";
        println!("cargo:rerun-if-changed={SOURCE}");
        println!("cargo:rerun-if-env-changed=LEXORA_RIME_INCLUDE");
        println!("cargo:rerun-if-env-changed=LEXORA_RIME_LIB");
        let mut build = cc::Build::new();
        build
            .cpp(true)
            .std("c++17")
            .warnings_into_errors(true)
            .file(SOURCE);
        if build.get_compiler().is_like_msvc() {
            build.flag("/EHsc");
        }
        if let (Some(include), Some(lib)) = (
            std::env::var_os("LEXORA_RIME_INCLUDE"),
            std::env::var_os("LEXORA_RIME_LIB"),
        ) {
            build.include(include).compile("lexora_rime_bridge");
            println!(
                "cargo:rustc-link-search=native={}",
                std::path::Path::new(&lib).display()
            );
            println!("cargo:rustc-link-lib=dylib=rime");
            return;
        }

        let probe = |metadata| {
            pkg_config::Config::new()
                .atleast_version("1.13")
                .cargo_metadata(metadata)
                .statik(false)
                .probe("rime")
                .expect("native requires librime >= 1.13 and its rime.pc")
        };
        let lib = probe(false);
        build
            .includes(lib.include_paths)
            .compile("lexora_rime_bridge");
        probe(true);
    }
}
