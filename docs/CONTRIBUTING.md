# Contributing

Bug reports and pull requests are welcome. For a large change, open an issue first.

- Code, messages and documentation are in English.
- `unsafe` is forbidden, and so are `unwrap`, `expect` and `panic!` outside the tests.
- Commands run without a shell. Whatever changes the system must support `--dry-run`.
- Each change that users can notice adds a line to `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md).
- The checks in the [Development](../README.md#development) section of the README must pass. After changing `list`, `restore`, `undo` or `finish`, run `tests/btrfs.sh` too.

## Releases

For the maintainer:

1. In `docs/CHANGELOG.md`, move `[Unreleased]` to `[X.Y.Z] - DATE` and update the links at the end.
2. Set the version in `Cargo.toml` and in `packaging/sdboot-restore.spec`, with `Release` at 1 and a new `%changelog` entry. Run `cargo check` to update `Cargo.lock`.
3. Commit, push and wait for CI.
4. Run the **Release** workflow by hand, and test the RPM of its artifacts in a virtual machine.
5. Push the tag `vX.Y.Z`. The workflow builds and signs the RPMs and creates a draft release.
6. Review the draft and publish it.

The private key is the secret `RPM_SIGNING_KEY` of the `release` environment.
