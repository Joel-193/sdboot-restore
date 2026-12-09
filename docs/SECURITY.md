# Security policy

Only the latest release receives fixes.

sdboot-restore runs as root and handles Secure Boot keys, so please report vulnerabilities in private: in the **Security** tab of the repository, choose **Report a vulnerability**. Do not open a public issue.

## Checking the downloads

The RPMs of each release are signed with the key in [packaging/RPM-GPG-KEY-sdboot-restore](../packaging/RPM-GPG-KEY-sdboot-restore), which is only used for this project. Its fingerprint is `7BAC D5CC 8793 4B53 6924 0855 7177 3FD6 2DE8 4C78`. `SHA256SUMS` is signed with the same key, in `SHA256SUMS.asc`.

The steps are in [Verifying the package](../README.md#verifying-the-package).
