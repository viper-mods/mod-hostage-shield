# Hostage Shield (Grab, Throw & Shoot)

Grab any nearby NPC as a human shield anywhere in freeroam (2 or L1/LB + Triangle/Y on PS5/Xbox controllers), aim and shoot at enemies/cops while holding them (with human-shield bullet absorption and enemy hesitation), shove/throw them forward (3 or L1/LB + Circle/B), or execute them point-blank (4 or L1/LB + Square/X). Includes D-Pad controller preset and VIper Launcher Key Bindings integration.

A [VIper](https://github.com/viper-community/viper) mod for GTA VI. Install it from the mod store
in the VIper launcher.

## Building

```sh
rustup target add x86_64-pc-windows-msvc
cargo build --release --locked
```

The DLL is `target/x86_64-pc-windows-msvc/release/viper_hostage_shield.dll`.

## Releasing

Bump `version` in `Cargo.toml`, add a `## v<version>` section to `CHANGELOG.md`, and merge the
change into `main` through a pull request. GitHub Actions builds and attests the DLL, and the
VIper marketplace publishes it after its checks. See
[docs/mod-repos.md](https://github.com/viper-community/viper/blob/main/docs/mod-repos.md).

Don't edit `.github/` or `CODEOWNERS`: they come from the VIper template.

## License

GPL-3.0-or-later. See `LICENSE`.

## Credits

- **jordan23** (`@jordan230747`, [Discord](https://discord.com/users/1187572662147485697)) — original Hold People Hostage Outside of Robberies request & playtesting
