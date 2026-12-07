# Clipwire Agent Instructions

## Project

- ClipWire is a Rust/egui desktop app that syncs plain-text clipboards over TLS. `src/desktop.rs` handles role selection, pairing dialogs, and the tray; `src/protocol.rs` defines the wire format; `src/clipboard/` contains the Wayland and X11 backends.
- Keep the README in American English and aligned with actual behavior. Keep the TLS and pairing requirements explicit. Never add a plaintext fallback.

## Desktop UI

- Use Rust with `eframe`/`egui`. Follow the LocalBell desktop client as the visual and interaction reference (`/home/antrax/Dev/localbell/server/src/ui.rs` when available). Reuse the ClipWire theme and widgets in `src/desktop/style.rs` instead of setting styles per screen.
- Use **Catppuccin Mocha** and an opaque window: Base for the background, Mantle for panels, Surface for controls, and Text/Subtext for labels. Use Mauve for section headings, their icons, and selection; Green for positive status and the comparison code; and Red only for errors and destructive actions.
- Use the bundled **CaskaydiaCove Nerd Font** for text and **Symbols Nerd Font** for UI icons from `assets/fonts/`. Keep visible text labels for controls; do not substitute emoji for UI icons. Use `assets/icon.png` for the window and system tray. Preserve the font notices when updating the assets.
- Use **14 egui points** for body text, fields, and buttons; **16** for section/dialog titles and their icons; **24** for the wordmark; and **28** for the pairing code. Use the shared spacing: 8 points between items, 16 between sections and inside cards, 20 at the window edges, and an 8-point card radius. Group related controls in panels, not stacks of separators. Keep UI copy in American English.
- Use one labeled, keyboard-accessible **Client / Server switch** for device mode, not two role buttons. On first launch, use one **Continue** action; afterward, keep the same switch visible and disable it while a session is active. Use a modal with **Yes / No** for pairing; closing it declines the request. Keep network work off the egui thread.
- Before shipping UI changes, check the normal and narrow layouts, keyboard navigation, first launch, configured states, and any changed dialogs. Prefer a nested Wayland compositor with an isolated D-Bus session, temporary `XDG_CONFIG_HOME`, and loopback endpoints for testing. Do not touch real clipboard contents, tray state, or saved pairings during isolated tests.

## End-of-Iteration Releases

At the end of every Pi iteration that changes tracked project files or adds project files, including documentation, publish one release on `origin/main`. Do not release read-only iterations.

1. Use `[package].version` in `Cargo.toml` as the only source of truth. Run `./scripts/bump-version.sh` once to increment the patch and update the README's CLI version example. Only the maintainer may set a new major or minor version. If they set one for the current release, run `./scripts/bump-version.sh --sync` to publish exactly that version without an additional patch bump.
2. Run `cargo check` to refresh the tracked `Cargo.lock`, then run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `cargo build --release --locked`. Verify that the lockfile's `clipwire` entry and `target/release/clipwire --version` match `Cargo.toml`. If a check fails, fix it without bumping the version again.
3. Verify that `origin` pushes only to `git@github.com:fredjunior54/clipwire.git`, that the outgoing history contains no secrets, and that the intended `vX.Y.Z` tag does not already exist locally or on `origin`. Review `git status --short` and the diff, stage only the iteration's files, and check the staged paths and diff. Include the changes, `Cargo.toml`, `Cargo.lock`, and `README.md` together in one commit. Use an American English Conventional Commit with a descriptive subject; an emoji after the prefix is welcome.
4. Push the release commit with `git push origin main`. Once that succeeds, create an annotated `vX.Y.Z` tag on that exact commit (use `vX.Y.Z` as the tag message), and publish it with `git push origin refs/tags/vX.Y.Z`. Verify that the remote tag points to the release commit. Never move or overwrite an existing tag. If either push fails, report which step failed and stop without another bump.
5. After verifying the remote tag, publish a source-only GitHub release with `gh release create "$tag" --repo fredjunior54/clipwire --verify-tag --title "$tag" --notes "$notes"`, where `tag` is `vX.Y.Z` and `notes` summarizes the changes in American English. Use only GitHub's automatic source archives; do not upload binaries or other assets. Verify that the release is published for the intended tag and has no uploaded assets. If release creation fails, report it and leave the published commit and tag in place.
