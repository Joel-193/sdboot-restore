#!/usr/bin/bash
# End-to-end test of list, restore, undo and finish on a real btrfs file system.
# It never touches the real root, ESP or EFI variables: bootctl and
# kernel-install are always replaced with fakes.
#
#   As root (in a virtual machine):  tests/btrfs.sh BINARY
#       Uses an image on a loop device.
#   As a normal user:                tests/btrfs.sh BINARY DIRECTORY_ON_BTRFS
#       Uses a user namespace and a temporary directory. mount and
#       "btrfs subvolume delete", which need real root, are also replaced.
set -euo pipefail

die() { echo "FAILED: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }

BINARY="$(readlink -f "${1:?usage: $0 BINARY [DIRECTORY_ON_BTRFS]}")"
command -v script > /dev/null || die "script is missing (Fedora: util-linux-script)"

# ------------------------------------------------------------------- set up
if [[ -z ${WORK:-} ]]; then
    if (( EUID == 0 )); then
        export WORK REAL_ROOT=1
        WORK="$(mktemp -d /var/tmp/sdboot-restore-test.XXXXXX)"
        truncate -s 512M "$WORK/image"
        mkfs.btrfs -q "$WORK/image"
        LOOP="$(losetup --find --show "$WORK/image")"
        export LOOP
        status=0
        unshare --mount bash "$0" "$@" || status=$?
        losetup --detach "$LOOP"
        rm -rf --one-file-system "$WORK"
    else
        base="${2:?as a normal user, give a directory on btrfs}"
        [[ $(stat -f -c %T "$base") == btrfs ]] || die "$base is not on btrfs"
        export WORK REAL_ROOT=0 LOOP=/dev/fake
        WORK="$(mktemp -d "$(readlink -f "$base")/sdboot-restore-test.XXXXXX")"
        status=0
        unshare --map-root-user --mount bash "$0" "$@" || status=$?
        find "$WORK" -depth -type d -inum 256 -exec btrfs property set {} ro false \;
        rm -rf "$WORK"
    fi
    exit "$status"
fi

FS="$WORK/fs"
ESP="$WORK/esp"
BIN="$WORK/bin"
LOG="$WORK/log"
KERNEL="$(uname -r)"
mkdir "$FS" "$ESP" "$BIN"
: > "$LOG"
mount -t tmpfs tmpfs /run
mkdir /run/lock
if (( REAL_ROOT )); then
    mount -t btrfs -o subvolid=5 "$LOOP" "$FS"
fi

fake() { cat > "$BIN/$1"; chmod 755 "$BIN/$1"; }
fake bootctl <<'FAKE'
#!/usr/bin/bash
echo "bootctl $*" >> "$LOG"
FAKE
fake kernel-install <<'FAKE'
#!/usr/bin/bash
echo "kernel-install $*" >> "$LOG"
FAKE
fake cp <<'FAKE'
#!/usr/bin/bash
[[ ${FAIL:-} != cp ]] || { echo "fake cp error" >&2; exit 1; }
sleep "${SLOW:-0}"
exec /usr/bin/cp "$@"
FAKE
fake btrfs <<'FAKE'
#!/usr/bin/bash
[[ ${FAIL:-} != "$2" ]] || { echo "fake btrfs error" >&2; exit 1; }
if [[ $2 == delete && $REAL_ROOT == 0 ]]; then
    [[ -z $(find "$3" -mindepth 1 -type d -inum 256) ]] || { echo "not empty" >&2; exit 1; }
    exec rm -r "$3"
fi
exec /usr/bin/btrfs "$@"
FAKE
if (( ! REAL_ROOT )); then
    # Called as: mount -t btrfs -o subvolid=5[,ro] DEVICE DIRECTORY
    fake mount <<'FAKE'
#!/usr/bin/bash
[[ "$1 $2 $3" == "-t btrfs -o" && $5 == /dev/fake ]] || { echo "bad mount: $*" >&2; exit 1; }
/usr/bin/mount --bind "$FS" "$6"
[[ $4 != *,ro ]] || /usr/bin/mount -o remount,bind,ro "$6"
FAKE
fi
export FS LOG
export PATH="$BIN:$PATH"

cat > "$WORK/config.toml" <<CONFIG
[restore]
device = "$LOOP"
esp = "$ESP"
CONFIG

entry() { # VERSION MACHINE_ID
    mkdir -p "$ESP/loader/entries" "$ESP/$2/$1"
    touch "$ESP/$2/$1/linux" "$ESP/$2/$1/initrd"
    printf 'title x\nversion %s\nmachine-id %s\nlinux /%s/%s/linux\ninitrd /%s/%s/initrd\n' \
        "$1" "$2" "$2" "$1" "$2" "$1" > "$ESP/loader/entries/$2-$1.conf"
}
kernel() { # ROOT VERSION
    mkdir -p "$1/usr/lib/modules/$2"
    touch "$1/usr/lib/modules/$2/vmlinuz"
}

# Snapshot 1: old kernel, old keys, no sdboot-restore. @: new kernel and keys.
root="$FS/@"
btrfs subvolume create "$root" > /dev/null
btrfs subvolume create "$FS/@home" > /dev/null
echo precious > "$FS/@home/file"
mkdir -p "$root"/{etc,run,proc,dev,mnt,var/lib/sbctl/keys,usr/bin,usr/local/bin}
ln -s bin "$root/usr/local/sbin"
echo me > "$root/etc/machine-id"
echo old > "$root/state"
echo old > "$root/var/lib/sbctl/keys/db.key"
kernel "$root" "$KERNEL"
btrfs subvolume create "$root/.snapshots" > /dev/null
mkdir "$root/.snapshots/1"
btrfs subvolume snapshot -r "$root" "$root/.snapshots/1/snapshot" > /dev/null
cat > "$root/.snapshots/1/info.xml" <<'XML'
<?xml version="1.0"?>
<snapshot><type>pre</type><num>1</num><date>2026-12-06 19:43:10</date><description>dnf install a&amp;b</description></snapshot>
XML
echo new > "$root/state"
echo new > "$root/var/lib/sbctl/keys/db.key"
chmod 600 "$root/var/lib/sbctl/keys/db.key"
touch "$root/usr/bin/sbctl"
kernel "$root" 99.1.0
btrfs subvolume create "$root/var/lib/portables" > /dev/null
btrfs subvolume create "$root/var/lib/portables/inner" > /dev/null
entry "$KERNEL" me
entry 99.1.0 me
entry 98.1.0 other

run() { "$BINARY" --config "$WORK/config.toml" "$@"; }
tree() { (cd "$FS" && find . -printf '%p %y %s %m\n' | sort); }
clean() {
    [[ -z $(find /run -mindepth 1 -name 'sdboot-restore.*' -not -path '/run/lock/*') ]] \
        || die "$1: the mount point was left behind"
}
fails() { # TEXT COMMAND...
    local text="$1" output
    shift
    if output="$("$@" 2>&1)"; then die "should have failed: $*"; fi
    [[ $output == *"$text"* ]] || die "expected '$text', got: $output"
    clean "$*"
}
backup() { (cd "$FS" && echo @.broken-*); }

# -------------------------------------------------------------------- tests
# snapper stores UTC; EST5 is five hours behind.
output="$(TZ=EST5 run list)"
[[ $output == *"    1  pre     2026-12-06 14:43:10  dnf install a&b"* ]] || die "list: $output"
clean list
ok "list"

before="$(tree)"
output="$(run restore 1 --dry-run 2>&1)"
[[ $(tree) == "$before" && ! -s $LOG ]] || die "--dry-run changed something"
[[ $output == *"[dry-run] mv "* && $output == *"/var/lib/portables/inner"* ]] || die "$output"
[[ $output == *"does not have sbctl"* ]] || die "no sbctl warning: $output"
clean "dry run"
ok "restore --dry-run changes nothing"

fails "does not exist" run restore 7 --yes
fails "there is no @.broken-*" run undo --yes
mv "$ESP/me/$KERNEL/linux" "$ESP/saved"
fails "would not boot" run restore 1 --yes
mv "$ESP/saved" "$ESP/me/$KERNEL/linux"
printf '[restore]\ndevice = "x"\n' > "$WORK/bad.toml"
fails "absolute path" "$BINARY" --config "$WORK/bad.toml" restore 1 --yes
fails "cannot ask for confirmation" setsid --wait "$BINARY" --config "$WORK/config.toml" restore 1
[[ $(tree) == "$before" ]] || die "a refused command changed something"
ok "refuses what cannot work"

FAIL=snapshot fails "nothing was changed" run restore 1 --yes
[[ $(tree) == "$before" ]] || die "the failed snapshot was not reverted"
ok "restore reverts if the snapshot fails"

FAIL="cp" fails "the restore is incomplete" run restore 1 --yes
[[ $(< "$root/state") == old ]] || die "unexpected state"
run undo --yes > /dev/null
[[ $(< "$root/state") == new && -e $root/.snapshots/1/info.xml ]] || die "undo after a failure"
ok "undo recovers a restore that failed halfway"

# The same, with .snapshots still in the backup and then without @.
mv "$root" "$FS/@.broken-20260101-000000"
/usr/bin/btrfs subvolume snapshot "$FS/@.broken-20260101-000000/.snapshots/1/snapshot" "$root" > /dev/null
sleep 1
fails "run: sudo sdboot-restore undo" run restore 1 --yes
run undo --yes > /dev/null
[[ $(< "$root/state") == new && -e $root/.snapshots/1/info.xml ]] || die "undo without .snapshots"
mv "$root" "$FS/@.broken-20260101-000000"
run undo --yes > /dev/null
[[ $(< "$root/state") == new && -e $root/.snapshots/1/info.xml ]] || die "undo without @"
ok "undo recovers the other intermediate states"

SLOW=2 "$BINARY" --config "$WORK/config.toml" restore 1 --yes > "$WORK/output" 2>&1 &
pid=$!
sleep 1
output="$(run undo --yes 2>&1)" && die "two commands ran at once"
[[ $output == *"another sdboot-restore is running"* ]] || die "$output"
kill -TERM "$pid"
kill -HUP "$pid"
wait "$pid" || die "a signal stopped the restore: $(< "$WORK/output")"
output="$(< "$WORK/output")"
[[ $output == *"please wait"* ]] || die "no warning after the signal: $output"
[[ $output == *"This snapshot predates the sdboot-restore package; after finish, run: sudo dnf install sdboot-restore"* ]] \
    || die "$output"
[[ $(< "$root/state") == old && $(< "$FS/$(backup)/state") == new ]] || die "wrong contents"
[[ -e $root/.snapshots/1/info.xml && ! -e $FS/$(backup)/.snapshots ]] || die "wrong .snapshots"
[[ $(< "$root/var/lib/sbctl/keys/db.key") == new ]] || die "the keys were not carried over"
[[ $(stat -c %a "$root/var/lib/sbctl/keys/db.key") == 600 ]] || die "wrong mode of the keys"
[[ $(< "$FS/$(backup)/var/lib/sbctl/keys/db.key") == new ]] || die "the backup lost its keys"
[[ $(cd "$root/var/lib" && echo sbctl*) == sbctl ]] || die "temporary copies left"
cmp "$BINARY" "$root/usr/local/bin/sdboot-restore" || die "the program was not copied"
[[ ! -e $root/usr/bin/sdboot-restore ]] || die "written to /usr/bin"
cmp "$WORK/config.toml" "$root/etc/sdboot-restore.toml" || die "the configuration was not copied"
[[ $(tail -n 1 "$LOG") == "bootctl set-oneshot me-$KERNEL.conf" ]] || die "$(tail -n 1 "$LOG")"
clean restore
ok "restore, with a concurrent command and signals in the middle"

fails "boot the normal system" run finish --yes
ok "finish refuses outside @"

# Ctrl+C at a question must unmount and exit.
# The exit status is saved inside because script does not report it after Ctrl+C.
script -qc "trap : INT; $BINARY --config $WORK/config.toml undo; echo \$? > $WORK/status" /dev/null \
    < <(sleep 1; printf '\003'; sleep 1) > /dev/null
[[ $(< "$WORK/status") == 130 ]] || die "Ctrl+C: exit status $(< "$WORK/status")"
clean "Ctrl+C"
[[ $(< "$root/state") == old ]] || die "a cancelled undo changed something"
ok "Ctrl+C at a question cancels and unmounts"

# finish, with @ as the root directory: the programs come from the host.
cat > "$WORK/in-root.sh" <<'INNER'
set -euo pipefail
root="$FS/@"
for dir in /bin /sbin /lib /lib64 /usr/sbin /usr/lib64; do
    if [[ -L $dir && ! -e $root$dir ]]; then /usr/bin/cp -P "$dir" "$root$dir"; fi
done
/usr/bin/mount --bind "$root/usr/lib/modules" /mnt
for dir in /usr/bin /usr/sbin /usr/lib /usr/lib64; do
    [[ -d $dir && ! -L $dir ]] || continue
    mkdir -p "$root$dir"
    /usr/bin/mount --bind "$dir" "$root$dir"
done
/usr/bin/mount --bind /mnt "$root/usr/lib/modules"
/usr/bin/mount --rbind /proc "$root/proc"
/usr/bin/mount --rbind /dev "$root/dev"
/usr/bin/mount --bind /run "$root/run"
mkdir -p "$root$WORK"
/usr/bin/mount --rbind "$WORK" "$root$WORK"
exec chroot "$root" "$@"
INNER
in_root() { unshare --mount bash "$WORK/in-root.sh" "$@"; }
cp "$BINARY" "$WORK/program"
finish=("$WORK/program" --config "$WORK/config.toml" finish)

: > "$LOG"
output="$(in_root "${finish[@]}" --dry-run 2>&1)" || die "$output"
[[ $output == *"[dry-run] kernel-install remove 99.1.0"* && $output != *98.1.0* ]] || die "$output"
[[ $output != *"sudo rm"* && -d $FS/$(backup) && ! -s $LOG ]] || die "$output"
ok "finish --dry-run changes nothing"

echo changed > "$root/var/lib/sbctl/keys/db.key"
fails "cannot ask for confirmation" in_root setsid --wait "${finish[@]}" --yes
[[ -d $FS/$(backup) ]] || die "finish deleted the only copy of the keys"
ok "finish --yes does not delete unique keys"

# Also in what the first undo discarded, which still had the keys of the snapshot.
for keys in "$FS"/@*/var/lib/sbctl/keys; do echo new > "$keys/db.key"; done
output="$(in_root "${finish[@]}" --yes 2>&1)" || die "$output"
[[ $(cd "$FS" && echo *) == "@ @home" ]] || die "left: $(ls "$FS")"
[[ $(< "$FS/@home/file") == precious && -e $root/.snapshots/1/snapshot/state ]] || die "lost data"
[[ $(< "$LOG") == "kernel-install remove 99.1.0" ]] || die "$(< "$LOG")"
[[ $output == *"sudo dnf install sdboot-restore && sudo rm /usr/local/sbin/sdboot-restore"* ]] || die "$output"
clean finish
ok "finish deletes only the backups and the orphan kernel"

echo "All tests passed."
