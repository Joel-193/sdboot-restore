# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-08

First release.

### Added

- `list`: the snapshots, with their local time, also from a system booted from one.
- `restore`: replace the root subvolume with a snapshot, keeping the current one and its Secure Boot keys.
- `undo`: go back to the replaced system, also after a restore that failed halfway.
- `finish`: delete the backups and the orphan kernels.
- `describe`: short descriptions for the snapper snapshots taken by dnf5, with `--test` to try a command line.
- `titles`: short titles for the kernel and snapshot entries of systemd-boot, with `--dry-run`.
- `config check` and `config show`: validate and inspect the configuration.
- Optional configuration in `/etc/sdboot-restore.toml`, with templates for the titles.
- `--version`: print the installed version.
- Integration files for dnf5, kernel-install and `snapper-sdboot.service`.
- RPM package for Fedora.

[Unreleased]: https://github.com/Joel-193/sdboot-restore/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/Joel-193/sdboot-restore/releases/tag/v0.1.0
