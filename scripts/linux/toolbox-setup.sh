#!/usr/bin/env bash
# Creates the toolbox "docura" (Fedora) and installs everything needed to
# build Docura inside it, so the host stays clean: the system packages from
# packages.txt, mise, and through mise the pinned Rust/Node/pnpm (mise.toml).
#
# Run on the host from anywhere in the repo:   scripts/linux/toolbox-setup.sh
# Then work in it:                             toolbox enter docura
#                                              mise run setup && mise run build
#
# Re-running is safe: an existing toolbox is reused and only updated.
set -euo pipefail

name="${DOCURA_TOOLBOX:-docura}"
release="${DOCURA_TOOLBOX_RELEASE:-$(rpm -E %fedora)}"
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [ ! -f /run/.toolboxenv ]; then
    if ! toolbox list --containers | awk 'NR>1 {print $2}' | grep -qx "$name"; then
        echo "== creating toolbox $name (Fedora $release) =="
        toolbox create --assumeyes --release "$release" "$name"
    fi
    exec toolbox run --container "$name" bash "$repo/scripts/linux/toolbox-setup.sh"
fi

# ---- inside the toolbox (sudo needs no password here) ----
echo "== system packages =="
mapfile -t pkgs < <(grep -v '^\s*\(#\|$\)' "$repo/scripts/linux/packages.txt")
sudo dnf install -y "${pkgs[@]}"

echo "== mise =="
if ! command -v mise >/dev/null; then
    sudo dnf install -y mise 2>/dev/null || {
        # Not in the Fedora repos: official installer into the container's /usr/local
        curl -fsSL https://mise.run | sudo MISE_INSTALL_PATH=/usr/local/bin/mise sh
    }
fi
mise --version

echo "== tools from mise.toml =="
cd "$repo"
mise trust
mise install

echo
echo "Done. Next:  toolbox enter $name  ->  cd $repo  ->  mise run setup"
