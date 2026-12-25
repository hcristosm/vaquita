//! Prints the license texts of every crate linked into the program, for the
//! binary packages. Fails if a crate has none.
//!
//! cargo run --release --example licenses -- TARGET > THIRD_PARTY_TEXTS.txt

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

/// Crates published without their license file; the text is in `licenses/`.
const MISSING: [(&str, &str); 9] = [
    ("accesskit", "accesskit"),
    ("ecolor", "egui"),
    ("eframe", "egui"),
    ("egui", "egui"),
    ("emath", "egui"),
    ("epaint", "egui"),
    ("epaint_default_fonts", "egui"),
    ("profiling", "profiling"),
    ("spirv", "spirv"),
];

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for path in fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
        let code = path.extension().is_some_and(|e| e == "rs" || e == "toml");
        let starts = ["licen", "copy", "notice", "unlicense", "authors"];
        let font = dir.ends_with("fonts") && name.ends_with(".txt");
        if path.is_dir() {
            collect(&path, out);
        } else if !code && (font || starts.iter().any(|s| name.starts_with(s))) {
            out.push(path);
        }
    }
}

fn main() {
    let target = env::args().nth(1).expect("usage: licenses TARGET");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let home = env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.unwrap_or_else(|| env::home_dir().unwrap().join(".cargo"));
    let registries: Vec<PathBuf> =
        fs::read_dir(home.join("registry/src")).unwrap().map(|e| e.unwrap().path()).collect();
    let tree = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "-e", "normal", "--prefix", "none", "--no-dedupe"])
        .args(["-f", "{p}|{l}|{r}", "--target", &target])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(tree.status.success(), "{}", String::from_utf8_lossy(&tree.stderr));

    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut crates: Vec<&str> = str::from_utf8(&tree.stdout).unwrap().lines().collect();
    crates.sort();
    crates.dedup();
    for line in crates {
        let [package, license, url] = line.split('|').collect::<Vec<_>>()[..] else {
            panic!("unexpected line: {line}")
        };
        let mut words = package.split(' ');
        let (name, version) = (words.next().unwrap(), &words.next().unwrap()[1..]);
        if name == env!("CARGO_PKG_NAME") {
            continue;
        }
        let folder = format!("{name}-{version}");
        let dir = registries.iter().map(|r| r.join(&folder)).find(|d| d.is_dir());
        let mut files = vec![];
        collect(&dir.unwrap_or_else(|| panic!("{folder} not found")), &mut files);
        let family = name.split(['-', '_']).next().unwrap();
        let known = |n: &str| MISSING.iter().find(|m| m.0 == n).map(|m| m.1);
        if let Some(file) = known(name).or_else(|| known(family)) {
            files.push(root.join("licenses").join(file).with_extension("txt"));
        }
        assert!(!files.is_empty(), "{folder} has no license text; add it to licenses/");
        for f in files {
            let text = String::from_utf8_lossy(&fs::read(&f).unwrap()).replace("\r\n", "\n");
            let who = format!("{name} {version} ({license}) {url}");
            let owners = texts.entry(text.trim().to_owned()).or_default();
            if !owners.contains(&who) {
                owners.push(who);
            }
        }
    }
    println!("Licenses of the software linked into VAQUITA for {target}.");
    println!("The Rust standard library is covered by COPYRIGHT-library.html.");
    texts.insert(
        include_str!("../licenses/bright-stars.txt").trim().to_owned(),
        vec!["Star positions of the sky map (MIT)".into()],
    );
    for (text, owners) in texts {
        println!("\n{}\n{}\n\n{text}", "=".repeat(78), owners.join("\n"));
    }
}
