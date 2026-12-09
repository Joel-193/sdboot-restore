# sdboot-restore

[![CI](https://github.com/Joel-193/sdboot-restore/actions/workflows/ci.yml/badge.svg)](https://github.com/Joel-193/sdboot-restore/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Joel-193/sdboot-restore)](https://github.com/Joel-193/sdboot-restore/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Roll Fedora back to a [snapper](http://snapper.io/) snapshot when it boots with systemd-boot, and undo it if needed.

It is the companion of [snapper-sdboot](https://codeberg.org/chf/snapper-sdboot), **which must be installed first**. Each one does a different job:

| | snapper-sdboot | sdboot-restore |
|---|---|---|
| Adds the snapshots to the boot menu | ✓ | |
| Makes a snapshot the permanent system, and can undo it | | ✓ |
| Shortens the titles of the boot menu | | ✓ |
| Takes a snapshot before and after each dnf5 transaction | | ✓ |

> [!WARNING]
> Early development: the rollback has only been tested in a virtual machine. Snapshots are not backups. Keep a copy of your data on another disk.

**Contents:** [Requirements](#requirements) · [Installation](#installation) · [Verifying the package](#verifying-the-package) · [Rolling back](#rolling-back) · [Commands](#commands) · [Configuration](#configuration) · [System integration](#system-integration) · [Development](#development)

## Requirements

- Fedora 45 on x86_64.
- **[snapper-sdboot](https://codeberg.org/chf/snapper-sdboot)**, from the COPR [krischan/snapper-sdboot](https://copr.fedorainfracloud.org/coprs/krischan/snapper-sdboot/).
- btrfs, by default on `/dev/mapper/root`, with the root in the subvolume `@` and mounted with `rootflags=subvol=@`. The device and the names can be changed in the [configuration](#configuration).
- snapper, with a configuration called `root` and `.snapshots` as a subvolume inside `@`.
- systemd-boot, with the entries and kernels that kernel-install writes to the ESP (`layout=bls`). Unified kernel images are not supported.

Check the layout before installing:

```
findmnt -no SOURCE,FSTYPE /
sudo snapper list
sudo bootctl status
```

With the default configuration, the first command shows `/dev/mapper/root[/@] btrfs`.

## Installation

### 1. Install snapper-sdboot

It is not in the Fedora repositories, so dnf cannot install it as a dependency until you enable its COPR:

```
sudo dnf copr enable krischan/snapper-sdboot
sudo dnf install snapper-sdboot
sudo snapper-sdboot list
```

The last command shows which snapshots have an entry in the boot menu.

### 2. Download sdboot-restore

From the [latest release](https://github.com/Joel-193/sdboot-restore/releases/latest), download these files to the same directory:

- `sdboot-restore-VERSION.fc45.x86_64.rpm`, the package;
- `SHA256SUMS`, the checksums;
- `RPM-GPG-KEY-sdboot-restore`, the public key.

### 3. Verify and install

Follow [Verifying the package](#verifying-the-package), and then:

```
sudo dnf install ./sdboot-restore-*.x86_64.rpm
sdboot-restore --version
sudo sdboot-restore list
```

If you already have `/etc/dnf/libdnf5-plugins/actions.d/snapper.actions`, rpm keeps it and writes the new one as `snapper.actions.rpmnew`.

## Verifying the package

Every release is signed with a key that is only used for this project. Its fingerprint is:

```
7BAC D5CC 8793 4B53 6924  0855 7177 3FD6 2DE8 4C78
```

1. Check that the download is complete:

   ```
   sha256sum -c --ignore-missing SHA256SUMS
   ```

   Each line must end in `OK`.

2. Check the fingerprint of the key. **If it is not the one above, stop:**

   ```
   gpg --show-keys --with-fingerprint RPM-GPG-KEY-sdboot-restore
   ```

3. Import the key and check the signature of the package:

   ```
   sudo rpm --import RPM-GPG-KEY-sdboot-restore
   rpm -Kv sdboot-restore-*.x86_64.rpm
   ```

   There must be a line with `signature`, the key ID `71773fd62de84c78` and `OK`. If that line is missing, or any line says `NOKEY`, `NOTFOUND` or `BAD`, **do not install it**.

The checksum only detects a damaged download. The signature proves who made the package.

Once installed, you can check it at any time:

```
rpm -qi sdboot-restore
rpm -V sdboot-restore
```

The `Signature` line of the first command shows the same key ID. The second one prints nothing if the files have not changed since they were installed; a line with `c` is a configuration file that you edited.

## Rolling back

1. List the snapshots and choose one. If the system does not start, boot a snapshot from the menu and do it from there.

   ```
   sudo sdboot-restore list
   ```

2. Review the steps, without changing anything:

   ```
   sudo sdboot-restore restore N --dry-run
   ```

3. Restore it and reboot right away. Keep the computer plugged in, and do not turn it off before `Done`.

   ```
   sudo sdboot-restore restore N
   sudo reboot
   ```

   The replaced system is kept as `@.broken-DATE`.

4. After rebooting, choose one:

   | Result | Command |
   |---|---|
   | Everything works | `sudo sdboot-restore finish` deletes the replaced system. **After this you cannot go back.** |
   | Something is wrong | `sudo sdboot-restore undo` returns to it. Then reboot. |

If `restore` stops halfway, **do not reboot**: run `sudo sdboot-restore undo`, which also recovers from that.

Good to know:

- Only `@` is replaced. `/home` stays as it is if it has its own top-level subvolume, such as `@home`.
- Everything installed after the snapshot disappears, sdboot-restore included. In that case `restore` leaves a temporary copy, so that `undo` and `finish` still work.
- The snapshot needs a kernel that is still on the ESP. Otherwise `restore` refuses, because it would not boot.
- The Secure Boot keys of sbctl (`/var/lib/sbctl`) are carried over, so they keep matching the firmware.

## Commands

| Command | What it does |
|---|---|
| `list` | Lists the snapshots that can be restored |
| `restore N` | Replaces the system with snapshot N |
| `undo` | Goes back to the replaced system |
| `finish` | Deletes the replaced systems and the orphan kernels |
| `titles` | Shortens the titles of the boot menu |
| `describe PID` | Prints the description of a running dnf5; used by the dnf5 integration |
| `describe --test "CMDLINE"` | Tries a description without dnf |
| `config check` | Validates the configuration |
| `config show` | Shows each value in use and where it comes from |

The first five need `sudo`. `restore`, `undo`, `finish` and `titles` accept `--dry-run`, which shows what they would do without changing anything. The first three ask for confirmation unless you add `--yes`. Use `--help` with any command for more.

## Configuration

`/etc/sdboot-restore.toml` is optional, and so is every key in it. See [packaging/sdboot-restore.toml](packaging/sdboot-restore.toml) for the keys and their defaults, and check your changes with `sdboot-restore config check`. Use `--config FILE` to try another file.

A broken file never breaks a dnf transaction or a kernel update: `describe` and `titles` print a warning and use the defaults. `list`, `restore`, `undo` and `finish` stop instead.

## System integration

The package installs these files, and there is nothing to enable:

| File | Purpose |
|---|---|
| `/etc/dnf/libdnf5-plugins/actions.d/snapper.actions` | Takes a snapshot before and after each dnf5 transaction |
| `/usr/lib/kernel/install.d/99-sdboot-restore-titles.install` | Shortens the titles when a kernel is added or removed |
| `/usr/lib/systemd/system/snapper-sdboot.service.d/sdboot-restore.conf` | Shortens the titles when snapper-sdboot writes its entries |

| Title before | Title after |
|---|---|
| `Fedora Linux 45 (Forty Five)` | `Fedora 45 - Kernel 7.3.7` |
| `Snapshot 15 (pre, 2026-12-06 19:43 UTC) dnf install btop` | `Snapshot 15 - dnf install btop` |

Only the `title` line of the entries it recognizes is changed. After editing the `titles.snapshot` template, run `sudo systemctl start snapper-sdboot.service` to apply it.

## Development

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
cargo test
cargo deny check
```

`tests/btrfs.sh` tests the rollback on a real btrfs file system, without root and without touching the system:

```
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
bash tests/btrfs.sh target/x86_64-unknown-linux-musl/release/sdboot-restore ~/.cache
```

To build the RPM as COPR does, in an isolated root, with the changes already committed:

```
sudo dnf install --setopt=install_weak_deps=False mock
git archive --prefix=sdboot-restore-0.1.0/ -o target/sdboot-restore-0.1.0.tar.gz HEAD
sudo mock -r fedora-45-x86_64 --no-bootstrap-image --spec packaging/sdboot-restore.spec --sources target --resultdir target/rpm
```

See [CHANGELOG.md](docs/CHANGELOG.md) for the changes of each version, [CONTRIBUTING.md](docs/CONTRIBUTING.md) to contribute and [SECURITY.md](docs/SECURITY.md) to report a vulnerability.

## License

[MIT](LICENSE)
