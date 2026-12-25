# Third-party licenses

No code was copied from other projects. `src/stars.tsv` holds data from the Yale Bright Star Catalogue in the version of https://github.com/brettonw/YaleBrightStarCatalog, MIT, Copyright (c) 2016 Bretton Wade (`licenses/bright-stars.txt`).

VAQUITA links these Rust crates, available under MIT or Apache-2.0, at the user's choice.

| Crate | Copyright notice in its `LICENSE-MIT` | Source |
|---|---|---|
| sha2, digest, block-buffer, crypto-common, cpufeatures, const-oid, hybrid-array | The RustCrypto Project Developers and others named in each crate | https://github.com/RustCrypto |
| typenum | Copyright (c) 2014 Paho Lurie-Gregg | https://github.com/paholg/typenum |
| cfg-if | Copyright (c) 2014 Alex Crichton | https://github.com/rust-lang/cfg-if |
| libc | Copyright (c) The Rust Project Developers | https://github.com/rust-lang/libc |

The viewer (feature `gui`, on by default) adds [egui and eframe](https://github.com/emilk/egui) (MIT or Apache-2.0) and their dependencies, about 250 crates. All use permissive licenses: MIT, Apache-2.0, BSD, ISC, Zlib or Unicode-3.0. The fonts built into egui are under OFL-1.1 and the Ubuntu Font Licence 1.0.

The search on the GPU (feature `gpu`, on by default) adds [wgpu](https://github.com/gfx-rs/wgpu) (MIT or Apache-2.0) and its dependencies, under the same kinds of license.

Each binary package includes `THIRD_PARTY_TEXTS.txt`, with the license texts of everything linked into it, and `COPYRIGHT-library.html`, for the Rust standard library. To produce the first one:

```
cargo run --release --example licenses -- x86_64-unknown-linux-gnu
```

A few crates are published without their license file. Their texts, copied from their repositories, are in `licenses/`.
