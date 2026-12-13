#!/usr/bin/env bash
# Linux ARM64 static PIE tools require neither Termux nor a system libc.
set -euo pipefail
umask 022
export LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1735689600
unset REALGCC CFLAGS CPPFLAGS LDFLAGS LIBS CC CROSS_COMPILE
recipe=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
bin="$recipe/../src/ssmcp/bin"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/ssmcp/magisk-unix"
target="${CARGO_TARGET_DIR:-$recipe/../../../target}/magisk-unix"
# The extracted release sidecar also builds offline on its own.
if [[ -f "$recipe/bash-5.3.tar.gz" ]]; then
    cache=$recipe
    target="$recipe/target"
    bin="$recipe/bin"
fi
mkdir -p "$cache" "$target" "$bin"
target=$(cd "$target" && pwd)
jobs=${CARGO_BUILD_JOBS:-4}
tmp=$(mktemp -d "$target/build.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

# Publish the original archives, official patches and recipe next to the ZIP.
mkdir "$tmp/sources"
cp "$recipe"/{build.sh,busybox.features,sources.lock} "$tmp/sources/"
while read -r sha url; do
    name=${url##*/}
    if ! printf '%s  %s\n' "$sha" "$cache/$name" | sha256sum --check --status; then
        if [[ "$cache" == "$recipe" ]]; then echo "Bad source: $name" >&2; exit 1; fi
        curl -fsSL --retry 2 --max-time 240 --proto '=https' -o "$tmp/$name" "$url"
        printf '%s  %s\n' "$sha" "$tmp/$name" | sha256sum --check
        install -m644 "$tmp/$name" "$cache/$name"
    fi
    cp "$cache/$name" "$tmp/sources/$name"
done < "$recipe/sources.lock"
cd "$tmp"
archive=ssmcp-magisk-unix-sources.tar.gz
tar --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
    --mode='u=rwX,go=rX' -cf - sources | gzip -n -1 > "$archive"
mv "$archive" "$target/"

# The archive includes this script and BusyBox's configuration.
key=$( { sha256sum < "$target/$archive"
         aarch64-linux-gnu-gcc -v 2>&1
         aarch64-linux-gnu-ld --version
       } | sha256sum | cut -d' ' -f1)
if [[ -d "$target/$key" ]]; then
    cp -p "$target/$key/"* "$bin/"
    exit 0
fi

mkdir payload
tar -xf sources/musl-1.2.6.tar.gz
tar -xf sources/bash-5.3.tar.gz
tar -xf sources/jq-1.8.2.tar.gz
tar -xf sources/busybox-1.38.0.tar.bz2
install -m644 musl-1.2.6/COPYRIGHT payload/musl-COPYRIGHT
install -m644 bash-5.3/COPYING payload/bash-COPYING
install -m644 busybox-1.38.0/LICENSE payload/busybox-LICENSE
install -m644 jq-1.8.2/COPYING payload/jq-COPYING
install -m644 jq-1.8.2/vendor/oniguruma/COPYING payload/oniguruma-COPYING
install -m644 sources/sources.lock payload/unix-sources.lock

build_unix() {
    (
        cd musl-1.2.6
        CC=aarch64-linux-gnu-gcc CROSS_COMPILE=aarch64-linux-gnu- CFLAGS=-fPIC \
            ./configure --target=aarch64-linux-musl --prefix="$tmp/musl" \
                --disable-shared --enable-wrapper=gcc
        make -j"$jobs"
        make install
    )
    for header in asm asm-generic linux; do
        ln -s "/usr/aarch64-linux-gnu/include/$header" "musl/include/$header"
    done
    # Use musl's relocation startup object for static PIE.
    export CC="$tmp/musl/bin/musl-gcc"
    sed -i 's|/Scrt1.o|/rcrt1.o|g; s|%{static:-static}|%{static:-static -pie --no-dynamic-linker}|' musl/lib/musl-gcc.specs
    # GCC 16 adds a glibc libatomic link by default. These tools do not use it.
    if aarch64-linux-gnu-gcc -fno-link-libatomic -E -x c /dev/null >/dev/null 2>&1; then
        sed -i 's/ "\$@" / -fno-link-libatomic "$@" /' "$CC"
    fi
    sed -i 's/ "\$@" / -fPIE "$@" /' "$CC"

    (
        cd bash-5.3
        for file in ../sources/bash53-*; do patch --batch -p0 < "$file"; done
        # Android provides /proc/self/fd even without /dev/fd symlinks.
        # musl supports getcwd(NULL, 0). Bash's cross-compile fallback scans
        # parent directories, which Android protects from the shell UID.
        bash_cv_getcwd_malloc=yes bash_cv_dev_fd=whacky bash_cv_dev_stdin=absent bash_cv_sys_named_pipes=present \
            CFLAGS="-O2 -std=gnu17 -ffile-prefix-map=$tmp=." LDFLAGS=-static \
            CC_FOR_BUILD='cc -std=gnu17' AR=aarch64-linux-gnu-ar RANLIB=aarch64-linux-gnu-ranlib \
            ./configure --host=aarch64-linux-musl --build="$(sh support/config.guess)" \
                --disable-nls --without-bash-malloc --enable-static-link
        make -j"$jobs" bash
        aarch64-linux-gnu-strip -o ../payload/bash bash
    )
    (
        cd busybox-1.38.0
        export CROSS_COMPILE=aarch64-linux-gnu-
        make allnoconfig </dev/null
        awk '!/^#/ {for(i=1;i<=NF;i++) print "CONFIG_"$i"=y"}' ../sources/busybox.features >wanted
        sed 's|^\(CONFIG_.*\)=y$|s/^# \1 is not set$/\1=y/|' wanted >options.sed
        sed -i -f options.sed -e 's/^CONFIG_SH_IS_ASH=y/# CONFIG_SH_IS_ASH is not set/' .config
        make oldconfig </dev/null
        if grep -Fvxf .config wanted; then echo 'Missing BusyBox features'; exit 1; fi
        make -j"$jobs" CC="$CC" busybox
        cp busybox ../payload/
    )
    (
        cd jq-1.8.2
        CFLAGS="-O2 -std=gnu17 -ffile-prefix-map=$tmp=." LDFLAGS=-static \
            AR=aarch64-linux-gnu-ar RANLIB=aarch64-linux-gnu-ranlib \
            ./configure --host=aarch64-linux-musl --build="$(sh config/config.guess)" \
                --disable-docs --disable-shared --enable-all-static --with-oniguruma=builtin
        make -j"$jobs"
        aarch64-linux-gnu-strip -o ../payload/jq jq
    )
    chmod 755 payload/bash payload/busybox payload/jq
    for elf in payload/bash payload/busybox payload/jq; do
        aarch64-linux-gnu-readelf -Whl "$elf" > headers
        grep -q 'Machine:.*AArch64' headers
        grep -q 'Type:.*DYN' headers
        if grep -q 'INTERP' headers; then echo "Unexpected loader in $elf"; exit 1; fi
    done
    # Both programs interpret the dollar signs on the target.
    # shellcheck disable=SC2016
    if command -v qemu-aarch64 >/dev/null; then
        qemu-aarch64 payload/bash --noprofile --norc -c \
            'read -ra v < <(echo 2 3); [[ $BASH_VERSION == 5.3.20* ]] && (( v[0] + v[1] == 5 ))'
        # Exercise physical pwd below a searchable but unreadable ancestor.
        mkdir -p private/home
        chmod 0111 private
        (
            trap 'chmod 0755 "$tmp/private"' EXIT
            cd private/home
            env -u PWD qemu-aarch64 ../../payload/bash --noprofile --norc -ec \
                '[[ $PWD = "$1" && $(pwd -P) = "$1" ]]' bash "$tmp/private/home"
        )
        qemu-aarch64 payload/jq -en '"ssmcp" | test("^ssm")' >/dev/null
        qemu-aarch64 payload/busybox --list >applets
        if grep -Ex 'su|sudo|login|bash|sh' applets; then exit 1; fi
        echo '2 3' | qemu-aarch64 payload/busybox awk '{exit $1+$2!=5}'
    fi
}

exec 3>&2
echo 'Building ARM64 Bash, BusyBox and jq'
trap 'r=$?; if (( r != 0 )); then tail -n 50 "$tmp/build.log" >&3; fi; rm -rf -- "$tmp"' EXIT
build_unix >build.log 2>&1
mv payload "$target/$key"
cp -p "$target/$key/"* "$bin/"
