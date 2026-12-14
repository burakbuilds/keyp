#!/bin/sh
# Installs or updates keyp from the latest release. KEYP_INSTALL_DIR changes where it goes.
set -eu

# A function, so that a partly downloaded script runs nothing.
main() {
    releases="https://github.com/burakbuilds/keyp/releases/latest/download"
    dir="${KEYP_INSTALL_DIR:-$HOME/.local/bin}"

    case "$(uname -s) $(uname -m)" in
        "Darwin arm64") target=aarch64-apple-darwin ;;
        "Darwin x86_64") target=x86_64-apple-darwin ;;
        "Linux x86_64") target=x86_64-unknown-linux-gnu ;;
        *) fail "no prebuilt binary for this system; see https://github.com/burakbuilds/keyp#install" ;;
    esac
    archive="keyp-$target.tar.gz"

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fsSL "$releases/$archive" -o "$tmp/$archive"
    curl -fsSL "$releases/SHA256SUMS" -o "$tmp/SHA256SUMS"
    if command -v sha256sum >/dev/null; then sha256="sha256sum"; else sha256="shasum -a 256"; fi
    sum=$(grep "  $archive\$" "$tmp/SHA256SUMS") || fail "the release has no checksum for $archive"
    (cd "$tmp" && echo "$sum" | $sha256 -c - >/dev/null) || fail "checksum mismatch; nothing was installed"

    tar -xzf "$tmp/$archive" -C "$tmp" keyp
    mkdir -p "$dir"
    # Replaced by renaming: macOS kills a binary that was overwritten in place.
    cp "$tmp/keyp" "$dir/.keyp.new"
    chmod 755 "$dir/.keyp.new"
    mv -f "$dir/.keyp.new" "$dir/keyp"
    echo "Installed $("$dir/keyp" --version) in $dir"
    add_to_path
}

add_to_path() {
    case ":$PATH:" in
        *":$dir:"*) return ;;
    esac
    if [ -n "${KEYP_INSTALL_DIR:-}" ]; then
        echo "Add $dir to your PATH to run keyp."
        return
    fi
    case "${SHELL:-}" in
        */zsh) profile="${ZDOTDIR:-$HOME}/.zshrc" ;;
        */bash)
            if [ "$(uname -s)" = Linux ]; then
                profile="$HOME/.bashrc"
            elif [ -f "$HOME/.bash_profile" ]; then
                profile="$HOME/.bash_profile"
            else
                profile="$HOME/.profile"
            fi
            ;;
        */fish)
            echo "Run this once, then open a new terminal: fish_add_path $dir"
            return
            ;;
        *) profile="$HOME/.profile" ;;
    esac
    line='export PATH="$HOME/.local/bin:$PATH"'
    if ! grep -qsF "$line" "$profile"; then
        printf '\n%s\n' "$line" >>"$profile"
        echo "Added $dir to your PATH in $profile."
    fi
    echo "Open a new terminal to use keyp."
}

fail() {
    echo "keyp: $1" >&2
    exit 1
}

main
