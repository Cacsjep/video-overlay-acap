// Embeds the built pages (ui/dist of the benchmark app, player-ui/dist of the player), gzip-compressed,
// in the camera build as tables of files. Without the `embed` feature the tables are empty and the
// Vite dev server serves the pages.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let mut table = String::new();
    for (name, folder) in [("BENCH", "ui"), ("PLAYER", "player-ui")] {
        table.push_str(&embed(name, folder));
    }
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("ui.rs"), table).unwrap();
    // The decoder layer (src/dec.c) and FFmpeg's libraries, linked statically. FFMPEG_DIR is the
    // prefix FFmpeg was installed to (see the Dockerfile).
    let ffmpeg = std::env::var("FFMPEG_DIR").expect("FFMPEG_DIR must name the built FFmpeg (see the Dockerfile)");
    cc::Build::new().file("src/dec.c").file("src/conv.c").include(format!("{ffmpeg}/include")).opt_level(2).compile("dec");
    println!("cargo:rustc-link-search=native={ffmpeg}/lib");
    for library in ["avformat", "avcodec", "swscale", "avutil"] {
        println!("cargo:rustc-link-lib=static={library}");
    }
    println!("cargo:rerun-if-changed=src/dec.c");
    println!("cargo:rerun-if-changed=src/conv.c");
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    println!("cargo:rerun-if-changed=build.rs");
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, files);
        } else {
            files.push(path);
        }
    }
}

/// The files of `<folder>/dist` as the table `pub static <name>`.
fn embed(name: &str, folder: &str) -> String {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join(folder).join("dist");
    let mut table = format!("pub static {name}: &[(&str, &[u8])] = &[\n");
    if std::env::var_os("CARGO_FEATURE_EMBED").is_some() {
        assert!(dist.join("index.html").exists(), "{folder}/dist is missing: run `npm run build` in {folder}/ first");
        let packed = Path::new(&std::env::var("OUT_DIR").unwrap()).join(folder);
        std::fs::create_dir_all(&packed).unwrap();
        let mut files = Vec::new();
        walk(&dist, &mut files);
        files.sort();
        for (i, file) in files.iter().enumerate() {
            let target = packed.join(format!("{i}.gz"));
            let mut encoder = flate2::write::GzEncoder::new(std::fs::File::create(&target).unwrap(), flate2::Compression::best());
            std::io::Write::write_all(&mut encoder, &std::fs::read(file).unwrap()).unwrap();
            encoder.finish().unwrap();
            let name = file.strip_prefix(&dist).unwrap().to_string_lossy().replace('\\', "/");
            let _ = writeln!(table, "    ({:?}, include_bytes!({:?})),", name, target.canonicalize().unwrap());
        }
        println!("cargo:rerun-if-changed={}", dist.display());
    }
    table.push_str("];\n");
    table
}
