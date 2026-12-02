fn main() {
    #[cfg(feature = "native")]
    {
        const SOURCE: &str = "src/native.cc";
        println!("cargo:rerun-if-changed={SOURCE}");

        let probe = |metadata| {
            pkg_config::Config::new()
                .atleast_version("1.13")
                .cargo_metadata(metadata)
                .statik(false)
                .probe("rime")
                .expect("native requires librime >= 1.13 and its rime.pc")
        };
        let lib = probe(false);
        cc::Build::new()
            .cpp(true)
            .std("c++11")
            .warnings_into_errors(true)
            .includes(lib.include_paths)
            .file(SOURCE)
            .compile("lexora_rime_bridge");
        probe(true);
    }
}
