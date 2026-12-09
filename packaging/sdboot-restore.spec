# Built with the crates packaged in Fedora, without network access.

Name:           sdboot-restore
Version:        0.1.0
Release:        1%{?dist}
Summary:        Roll back to snapper snapshots and shorten systemd-boot menu titles

# The program is MIT; the rest comes from the crates linked into it.
# See LICENSE.dependencies.
License:        MIT AND (MIT OR Apache-2.0) AND (Unlicense OR MIT)
URL:            https://github.com/Joel-193/sdboot-restore
Source0:        %{url}/archive/v%{version}/%{name}-%{version}.tar.gz

# Architectures with systemd-boot where the program is meant to run.
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo-rpm-macros >= 24
BuildRequires:  systemd-rpm-macros

Requires:       /usr/bin/bootctl
Requires:       /usr/bin/kernel-install
Requires:       btrfs-progs
Requires:       coreutils
# Runs snapper.actions, and owns its directory.
Requires:       libdnf5-plugin-actions
Requires:       snapper
Requires:       util-linux-core
# Not in Fedora: it comes from its own COPR.
Recommends:     snapper-sdboot

%description
Companion to snapper-sdboot for Fedora with systemd-boot, btrfs and snapper.
It rolls the system back to a snapper snapshot, and can undo it; shortens the
titles of the boot menu; and takes a snapshot with a short description before
and after each dnf5 transaction.

%prep
%autosetup -p1
# The source may come from a file system without Unix permissions.
chmod 0644 LICENSE README.md docs/CHANGELOG.md
%cargo_prep

%generate_buildrequires
%cargo_generate_buildrequires

%build
%cargo_build
%{cargo_license_summary}
%{cargo_license} > LICENSE.dependencies

%install
%cargo_install
install -Dpm 0644 packaging/sdboot-restore.toml \
    %{buildroot}%{_sysconfdir}/sdboot-restore.toml
install -Dpm 0644 packaging/snapper.actions \
    %{buildroot}%{_sysconfdir}/dnf/libdnf5-plugins/actions.d/snapper.actions
install -Dpm 0755 packaging/99-sdboot-restore-titles.install \
    %{buildroot}%{_prefix}/lib/kernel/install.d/99-sdboot-restore-titles.install
install -Dpm 0644 packaging/snapper-sdboot.service.d/sdboot-restore.conf \
    %{buildroot}%{_unitdir}/snapper-sdboot.service.d/sdboot-restore.conf

%check
%cargo_test

%files
%license LICENSE LICENSE.dependencies
%doc README.md docs/CHANGELOG.md
%{_bindir}/sdboot-restore
%config(noreplace) %{_sysconfdir}/sdboot-restore.toml
%config(noreplace) %{_sysconfdir}/dnf/libdnf5-plugins/actions.d/snapper.actions
%{_prefix}/lib/kernel/install.d/99-sdboot-restore-titles.install
%dir %{_unitdir}/snapper-sdboot.service.d
%{_unitdir}/snapper-sdboot.service.d/sdboot-restore.conf

%changelog
* Tue Dec 08 2026 Joel Cedeño <131204424+Joel-193@users.noreply.github.com> - 0.1.0-1
- Initial package
