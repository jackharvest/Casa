#!/bin/sh
# Builds a release tarball for a linux-v* GitHub release:
#   dist/casa-<version>-linux-<arch>.tar.gz  and  dist/casa-<version>-linux-<arch>.SHA256SUMS
# Never use the asset suffixes .zip, .sha256 or .sig: the Mac app's updater picks
# the first release asset ending in each of those.
set -eu
cd "$(dirname "$0")/.."
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
ARCH="$(uname -m)"
NAME="casa-$VERSION-linux-$ARCH"
cargo build --release
rm -rf "dist/$NAME" && mkdir -p "dist/$NAME/scripts" "dist/$NAME/data"
install -m755 target/release/casa "dist/$NAME/casa"
strip "dist/$NAME/casa" 2>/dev/null || true
install -m755 scripts/install.sh "dist/$NAME/scripts/"
install -m644 data/* "dist/$NAME/data/"
install -m644 README.md "dist/$NAME/"
install -m644 ../LICENSE "dist/$NAME/"
tar -C dist -czf "dist/$NAME.tar.gz" "$NAME"
(cd dist && sha256sum "$NAME.tar.gz" > "$NAME.SHA256SUMS")
echo "dist/$NAME.tar.gz"
