# Clipwire Agent Instructions

## Project

- ClipWire is a Rust/egui desktop app that syncs plain-text clipboards over TLS. `src/desktop.rs` handles role selection, pairing dialogs, and the tray; `src/protocol.rs` defines the wire format; `src/clipboard/` contains the Wayland and X11 backends.
- Keep the README in American English and aligned with actual behavior. Keep the TLS and pairing requirements explicit. Never add a plaintext fallback.

## End-of-Iteration Releases

At the end of every Pi iteration that changes tracked project files or adds project files, including documentation, publish one release on `origin/main`. Do not release read-only iterations.

1. Use `[package].version` in `Cargo.toml` as the only source of truth. Run `./scripts/bump-version.sh` once to increment the patch and update the README's CLI version example. Only the maintainer may set a new major or minor version. If they set one for the current release, run `./scripts/bump-version.sh --sync` to publish exactly that version without an additional patch bump.
2. Run `cargo check` to refresh the tracked `Cargo.lock`, then run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo build --release --locked`. Verify that the lockfile's `clipwire` entry and `target/release/clipwire --version` match `Cargo.toml`. If a check fails, fix it without bumping the version again.
3. Verify that `origin` pushes only to `git@github.com:fredjunior54/clipwire.git`, that the outgoing history contains no secrets, and that the intended `vX.Y.Z` tag does not already exist locally or on `origin`. Review `git status --short` and the diff, stage only the iteration's files, and check the staged paths and diff. Include the changes, `Cargo.toml`, `Cargo.lock`, and `README.md` together in one commit. Use an American English Conventional Commit with a descriptive subject; an emoji after the prefix is welcome.
4. Push the release commit with `git push origin main`. Once that succeeds, create an annotated `vX.Y.Z` tag on that exact commit (use `vX.Y.Z` as the tag message), and publish it with `git push origin refs/tags/vX.Y.Z`. Verify that the remote tag points to the release commit. Never move or overwrite an existing tag. If either push fails, report which step failed and stop without another bump.
5. After verifying the remote tag, publish a source-only GitHub release with `gh release create "$tag" --repo fredjunior54/clipwire --verify-tag --title "$tag" --notes "$notes"`, where `tag` is `vX.Y.Z` and `notes` summarizes the changes in American English. Use only GitHub's automatic source archives; do not upload binaries or other assets. Verify that the release is published for the intended tag and has no uploaded assets. If release creation fails, report it and leave the published commit and tag in place.
