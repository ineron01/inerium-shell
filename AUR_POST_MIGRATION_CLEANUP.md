# Post-AUR Migration Cleanup Checklist (Target: `v0.3.1`)

This file tracks legacy installer code kept temporarily in `v0.3.0` while AUR registration is unavailable (HTTP 503). Once AUR is open, packages are published, and users have migrated to `paru -S inerium-shell-bin`, complete the following cleanup in `v0.3.1`:

- [ ] Remove `install.sh`, the entire `scripts/install/` directory, and `scripts/verify-installer-dryrun.sh`.
- [ ] Audit and remove remaining `./install.sh` / `--uninstall` instructions from `README.md`, `README.ru.md`, and `docs/`.
- [ ] Remove legacy installer/manifest branches in `inerium-ctl`, `crates/inerium-tools/src/tools/check.rs`, and any remaining references to `05-manifest.sh` if no longer needed.
- [ ] Update `.github/workflows/ci.yml` if it still references removed installer verification scripts.
- [ ] Delete this `AUR_POST_MIGRATION_CLEANUP.md` file in the cleanup commit.
