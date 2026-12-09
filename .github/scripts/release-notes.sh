#!/usr/bin/bash
# Prints the description of a release: downloads, how to check them and the
# changes of that version. Without DIRECTORY, it only checks the changelog.
set -euo pipefail

version="${1:?usage: $0 VERSION [DIRECTORY]}"
dir="${2:-}"
url="https://github.com/Joel-193/sdboot-restore/releases/download/v$version"

changes="$(awk -v heading="## [$version] - " '
    index($0, heading) == 1 { found = 1; next }
    /^## / || /^\[[^]]*\]: / { found = 0 }
    found
' docs/CHANGELOG.md)"
[[ $changes == *[![:space:]]* ]] || { echo "docs/CHANGELOG.md has no section for $version" >&2; exit 1; }
[[ -n $dir ]] || exit 0

echo "## Download"
echo
echo "| System | Architecture | Package | SHA-256 |"
echo "|---|---|---|---|"
for path in "$dir"/*.rpm; do
    file="${path##*/}"
    [[ $file =~ \.fc([0-9]+)\.([^.]+)\.rpm$ ]] || { echo "unexpected name: $file" >&2; exit 1; }
    fedora="${BASH_REMATCH[1]}"
    arch="${BASH_REMATCH[2]}"
    sum="$(sha256sum "$path" | cut -d ' ' -f 1)"
    if [[ $arch == src ]]; then
        source_row="| Source | | [$file]($url/$file) | \`$sum\` |"
    else
        package="$file"
        echo "| Fedora $fedora | $arch | [$file]($url/$file) | \`$sum\` |"
    fi
done
echo "${source_row:?there is no source package}"
cat <<NOTES

Download the package, \`SHA256SUMS\` and \`RPM-GPG-KEY-sdboot-restore\` to the same directory. Check them before installing, as explained in [Verifying the package](https://github.com/Joel-193/sdboot-restore#verifying-the-package):

\`\`\`
sha256sum -c --ignore-missing SHA256SUMS
sudo rpm --import RPM-GPG-KEY-sdboot-restore
rpm -Kv ${package:?there is no binary package}
sudo dnf install ./$package
\`\`\`

## Changes
$changes
NOTES
