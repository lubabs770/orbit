# Packaging Orbit (draft)

Nothing here is published. Every channel below starts from a tagged
release (`v*`), which Sam creates; the release workflow then builds
archives for Linux x86_64, macOS arm64 and Windows x86_64 as a **draft**
GitHub release.

## What a package must install

| Piece | Where | Why |
| --- | --- | --- |
| `orbit` binary | on `PATH` | |
| `runtime/` folder | `<prefix>/share/orbit/runtime` (or next to the binary) | built-in Lua (keymap, statusline) and themes; Orbit won't start usefully without it |
| `LICENSE-MIT`, `LICENSE-APACHE` | package docs | dual licence |

Orbit finds `runtime/` in this order: `$ORBIT_RUNTIME`, `<exe dir>/runtime`,
`<exe dir>/../share/orbit/runtime`. Themes in `runtime/themes/` are MPL-2.0
(ported from Helix) and must keep their headers.

Build needs Rust 1.90+ and a C compiler (LuaJIT and the tree-sitter grammars
are compiled in). No runtime dependencies besides libc.

## Release checklist

1. Sam picks the default theme (open decision) and tags `vX.Y.Z` on `main`.
2. Wait for the Release workflow; check the draft release has 3 archives.
3. Smoke-test one archive: `./orbit --version`, open a file, `:theme`, `:q`.
4. Publish the draft release.
5. Update the channels below with the new version and checksums.

## Homebrew (macOS, Linux)

Template: [homebrew/orbit.rb](homebrew/orbit.rb). It builds from the source
tarball, which works on every platform Homebrew supports.

1. Create the tap repo `lubabs770/homebrew-orbit` (personal account).
2. `curl -sL https://github.com/lubabs770/orbit/archive/refs/tags/vX.Y.Z.tar.gz | shasum -a 256`
3. Copy the template to `Formula/orbit.rb`, fill in `VERSION` and `SHA256`.
4. `brew install --build-from-source ./Formula/orbit.rb && brew test orbit && brew audit --strict orbit`
5. Users: `brew install lubabs770/orbit/orbit`.

homebrew-core needs a notable, public project; the tap comes first.

## AUR (Arch)

Two packages, as is usual: `orbit-editor` (build from source with
`cargo build --release --locked`) and `orbit-editor-bin` (the Linux archive).
The plain name `orbit` may already be taken there; check before choosing.
`package()` installs the binary to `/usr/bin/orbit` and `runtime/` to
`/usr/share/orbit/runtime`.

## winget (Windows)

Submit a manifest to `microsoft/winget-pkgs` pointing at the Windows zip,
with `orbit.exe` as a portable command and `runtime\` beside it (the zip
already has that layout). `wingetcreate new <zip url>` generates it.

## cargo

`cargo install --git https://github.com/lubabs770/orbit orbit` works today,
but cargo installs only the binary: set `ORBIT_RUNTIME` to a checkout's
`runtime/`. Publishing to crates.io would need the runtime embedded in the
binary first (follow-up; `include_dir`-style or a build script).

## Gaps before 1.0

- Release targets: add macOS x86_64 and Linux arm64 (and maybe musl) to
  `release.yml`.
- macOS: archives are unsigned; Gatekeeper will quarantine a downloaded
  binary (`xattr -d com.apple.quarantine orbit`). Homebrew builds from
  source, so it is unaffected.
- No man page yet; `orbit --help` is the reference.
