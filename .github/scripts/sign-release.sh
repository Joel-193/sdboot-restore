#!/usr/bin/bash
# Signs the RPMs in a directory, checks them with the public key of the
# repository and writes SHA256SUMS. The private key comes in RPM_SIGNING_KEY.
set -euo pipefail

dir="${1:?usage: $0 DIRECTORY}"
public_key=packaging/RPM-GPG-KEY-sdboot-restore
: "${RPM_SIGNING_KEY:?the signing key is missing}"
[[ -f $public_key ]] || { echo "$public_key is missing" >&2; exit 1; }

GNUPGHOME="$(mktemp -d)"
database="$(mktemp -d)"
export GNUPGHOME
trap 'gpgconf --kill gpg-agent || true; rm -rf "$GNUPGHOME" "$database"' EXIT

gpg --batch --quiet --import <<< "$RPM_SIGNING_KEY"
unset RPM_SIGNING_KEY
fingerprint="$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1 == "fpr" && !found { print $10; found = 1 }')"

rpmsign --define "_openpgp_sign gpg" --define "_openpgp_sign_id $fingerprint" \
    --addsign "$dir"/*.rpm

# "all" also rejects packages without a signature. The empty database only
# trusts the published key, so signing with another one fails here.
rpmkeys --dbpath "$database" --import "$public_key"
rpmkeys --dbpath "$database" --define "_pkgverify_level all" --checksig --verbose "$dir"/*.rpm

cp "$public_key" "$dir/"
cd "$dir"
sha256sum -- *.rpm RPM-GPG-KEY-sdboot-restore > SHA256SUMS
gpg --batch --yes --local-user "$fingerprint" --armor --detach-sign SHA256SUMS
cat SHA256SUMS
