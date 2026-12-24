#!/bin/sh
# Installs lyceum-cli on Linux and macOS, for this user only:
#
#   curl -fsSL https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/install.sh | sh
#
# LYCEUM_CLI_VERSION=v0.1.0 picks a version, LYCEUM_CLI_DIR another folder.
set -eu

case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) echo "no binary for $(uname -m); build it with cargo" >&2; exit 1 ;;
esac
case "$(uname -s)" in
  Linux) system=unknown-linux-musl ;;
  # Macs with Apple chips run the Intel one through Rosetta.
  Darwin) system=apple-darwin; arch=x86_64 ;;
  *) echo "no binary for $(uname -s); build it with cargo" >&2; exit 1 ;;
esac

name="lyceum-cli-$arch-$system"
folder="${LYCEUM_CLI_DIR:-$HOME/.local/bin}"
releases="https://github.com/Higino-Neto/lyceum-cli/releases"
if [ -n "${LYCEUM_CLI_VERSION:-}" ]; then from="$releases/download/$LYCEUM_CLI_VERSION"; else from="$releases/latest/download"; fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL -o "$work/$name.tar.gz" "$from/$name.tar.gz"
curl -fsSL -o "$work/SHA256SUMS" "$from/SHA256SUMS"
cd "$work"
grep " $name.tar.gz\$" SHA256SUMS > sum
if command -v sha256sum > /dev/null; then sha256sum -c sum > /dev/null; else shasum -a 256 -c sum > /dev/null; fi
tar -xzf "$name.tar.gz"
mkdir -p "$folder"
# Renamed into place, so a running copy is not disturbed.
cp "$name/lyceum-cli" "$folder/.lyceum-cli.new"
chmod 755 "$folder/.lyceum-cli.new"
mv "$folder/.lyceum-cli.new" "$folder/lyceum-cli"
echo "$("$folder/lyceum-cli" --version) is in $folder"
case ":$PATH:" in *":$folder:"*) ;; *) echo "Add $folder to your PATH to call it by name." ;; esac
