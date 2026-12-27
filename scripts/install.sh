#!/bin/sh
# Installs the Kraken compiler on macOS and Linux. `--help` lists the options.
#
#   curl -fsSL https://kraken.thesunset.live/install.sh | sh
#
# There is one archive for each platform, and its SHA-256 checksum in a file next to it:
#
#   kraken-<macos|linux>-<arm64|x64>.tar.gz
#   kraken-<macos|linux>-<arm64|x64>.tar.gz.sha256
#
# The archive has the program `kraken`, either at the top or in a folder.
#
# The backquotes in the messages are only text:
# shellcheck disable=SC2016
set -eu

# Where the releases are on GitHub, as owner/name. It is empty until the repository is public. Until then the
# archives come from the website, which only has the newest version.
KRAKEN_RELEASE_REPO=""
KRAKEN_DOWNLOADS="https://kraken.thesunset.live/download"

usage() {
    cat <<'TEXT'
Install the Kraken compiler.

usage:
  install.sh [--add-to-path] [-h | --help]

options:
  --add-to-path          add the install folder to your shell profile
  -h, --help             show this help

environment variables:
  KRAKEN_VERSION         version to install
  KRAKEN_INSTALL_URL     archive URL or local file path to install from
  KRAKEN_INSTALL_SHA256  expected SHA-256 checksum of the archive
  KRAKEN_INSTALL_DIR     install folder (default: $HOME/.kraken/bin)
TEXT
}

fail() {
    printf 'error: %s\n' "$1" >&2
    shift
    [ $# -eq 0 ] || printf '%s\n' "$@" >&2
    exit 1
}

has() {
    command -v "$1" >/dev/null 2>&1
}

# Everything is in functions, so nothing runs if only a part of this script was downloaded.
main() {
    add_to_path=no
    for arg in "$@"; do
        case $arg in
            --add-to-path) add_to_path=yes ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) fail "unknown option \`$arg\`" "Run with \`--help\` to see available options." ;;
        esac
    done

    find_platform
    find_archive
    find_folder
    has tar || fail "\`tar\` is required to unpack Kraken. Install tar and run this script again."

    work=
    staged=
    trap 'rm -rf "$work" "$staged"' EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    work=$(mktemp -d "${TMPDIR:-/tmp}/kraken-install.XXXXXX")

    printf 'Downloading Kraken for %s from %s...\n' "$platform" "$url"
    download "$url" "$work/kraken.tar.gz"
    verify "$work/kraken.tar.gz"
    unpack "$work/kraken.tar.gz"
    install_program
    set_up_path

    printf '\nRunning kraken doctor...\n'
    if ! "$dir/kraken" doctor </dev/null; then
        printf 'Note: Kraken is installed, but `kraken doctor` found a setup issue above.\n'
    fi
}

# Sets `platform`, for people, and `system` and `processor`, for the name of the archive.
find_platform() {
    os=$(uname -s)
    arch=$(uname -m)
    case $os in
        Darwin) system=macos platform=macOS ;;
        Linux) system=linux platform=Linux ;;
        *) system= ;;
    esac
    case $arch in
        arm64 | aarch64) processor=arm64 ;;
        x86_64 | amd64) processor=x64 ;;
        *) processor= ;;
    esac
    if [ -z "$system" ] || [ -z "$processor" ]; then
        fail "unsupported platform \`$os $arch\`. Kraken supports macOS and Linux on arm64 and x64."
    fi
    # A program for Intel that runs on an Apple processor is told that the processor is Intel.
    if [ "$system" = macos ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
        processor=arm64
    fi
    platform="$platform $processor"
}

# Sets `url`, and `checksum` to the expected checksum, `file` if it is in a file next to the archive, or
# nothing.
find_archive() {
    checksum=${KRAKEN_INSTALL_SHA256:-}
    if [ -n "${KRAKEN_INSTALL_URL:-}" ]; then
        url=$KRAKEN_INSTALL_URL
    elif [ -n "$KRAKEN_RELEASE_REPO" ]; then
        version=${KRAKEN_VERSION:-latest}
        version=${version#v}
        case $version in
            latest) release=latest/download ;;
            *) release=download/v$version ;;
        esac
        url=https://github.com/$KRAKEN_RELEASE_REPO/releases/$release/kraken-$system-$processor.tar.gz
        checksum=${checksum:-file}
    else
        case ${KRAKEN_VERSION:-latest} in
            latest) ;;
            *) fail "only the newest version can be installed for now" "Run this script again without KRAKEN_VERSION." ;;
        esac
        url=$KRAKEN_DOWNLOADS/kraken-$system-$processor.tar.gz
        checksum=${checksum:-file}
    fi
    case $url in
        http://*)
            [ -n "$checksum" ] || fail "refusing to download over \`http://\` without a checksum" \
                "Use \`https://\`, or set KRAKEN_INSTALL_SHA256 to verify the download."
            ;;
    esac
}

find_folder() {
    if [ -n "${KRAKEN_INSTALL_DIR:-}" ]; then
        dir=$KRAKEN_INSTALL_DIR
    elif [ -n "${HOME:-}" ]; then
        dir=$HOME/.kraken/bin
    else
        fail "\`HOME\` is not set. Set KRAKEN_INSTALL_DIR to choose an install folder."
    fi
}

# download URL FILE
download() {
    case $1 in
        https://* | http://*)
            if has curl; then
                # An https address can't lead to one without encryption.
                case $1 in
                    https://*) protocols='=https' ;;
                    *) protocols='=http,https' ;;
                esac
                curl -fsSL --proto "$protocols" --connect-timeout 30 --retry 2 -o "$2" "$1" && return
            elif has wget; then
                wget -q -O "$2" "$1" && return
            else
                fail "\`curl\` or \`wget\` is required to download Kraken. Install one and run this script again."
            fi
            ;;
        *) cat <"${1#file://}" >"$2" && return ;;
    esac
    fail "could not download \`$1\`" "Check the URL and your internet connection, then try again."
}

# Compares the archive with its checksum, if there is one.
verify() {
    if [ -z "$checksum" ]; then
        printf 'No checksum was given, so the download was not verified.\n'
        return
    fi
    if [ "$checksum" = file ]; then
        download "$url.sha256" "$work/checksum"
        checksum=$(cat "$work/checksum")
    fi
    if has sha256sum; then
        actual=$(sha256sum <"$1")
    elif has shasum; then
        actual=$(shasum -a 256 <"$1")
    elif has openssl; then
        actual=$(openssl dgst -sha256 <"$1")
        actual=${actual##* }
    else
        fail "\`sha256sum\`, \`shasum\`, or \`openssl\` is required to verify the download. Install one and run this script again."
    fi
    # The name of the file can be behind a checksum.
    actual=${actual%% *}
    expected=$(printf '%s\n' "${checksum%%[[:space:]]*}" | tr 'A-F' 'a-f')
    if [ "$actual" != "$expected" ]; then
        fail "SHA-256 checksum mismatch; nothing was installed" "  expected: $expected" "  actual:   $actual"
    fi
    printf 'Checksum verified.\n'
}

# Sets `program` to the new `kraken`, in the temporary folder.
unpack() {
    mkdir "$work/files"
    tar -xzf "$1" -C "$work/files" || fail "could not unpack the downloaded archive"
    for program in "$work"/files/kraken "$work"/files/bin/kraken "$work"/files/*/kraken "$work"/files/*/bin/kraken; do
        if [ -f "$program" ] && [ ! -L "$program" ]; then
            return
        fi
    done
    fail "the downloaded archive does not contain a \`kraken\` binary"
}

# Puts `program` in `dir`. An older Kraken there is only replaced once the new one has started.
install_program() {
    no_access="cannot write to \`$dir\`. Set KRAKEN_INSTALL_DIR to a writable folder and try again."
    mkdir -p -- "$dir" || fail "$no_access"
    dir=$(CDPATH='' cd -- "$dir" && pwd) || fail "$no_access"
    [ ! -d "$dir/kraken" ] || fail "$no_access"
    staged=$dir/.kraken-new-$$
    cat <"$program" >"$staged" || fail "$no_access"
    chmod 755 "$staged"
    version=$("$staged" --version </dev/null) || version=
    case $version in
        "kraken "*) ;;
        *) fail "downloaded \`kraken\` failed to run on this machine; nothing was changed" ;;
    esac
    mv -f "$staged" "$dir/kraken" || fail "$no_access"
    printf 'Installed %s to %s\n' "$version" "$dir/kraken"
}

# Says how to add `dir` to PATH, or does it if that was asked for.
set_up_path() {
    in_path=no
    case ":${PATH:-}:" in
        *":$dir:"* | *":$dir/:"*) in_path=yes ;;
    esac
    find_profile
    if [ "$add_to_path" = yes ]; then
        add_line
    elif [ "$in_path" = no ]; then
        say_line
    fi
    if [ "$in_path" = yes ]; then
        other=$(command -v kraken) || other=
        if [ -n "$other" ] && [ "$other" != "$dir/kraken" ] && [ "$other" != "$dir//kraken" ]; then
            printf 'Note: another `kraken` at `%s` comes first in your PATH.\n' "$other"
            printf 'Remove it or move `%s` earlier in PATH to use the new one.\n' "$dir"
        fi
    fi
}

# Sets `profile` to the file that the user's shell reads when it starts, `shown` to a short name for it, and
# `line` to what it needs.
find_profile() {
    home=${HOME:-"~"}
    shell=${SHELL:-}
    shell=${shell##*/}
    line="export PATH=\"$(printf '%s\n' "$dir" | sed 's/[\\"$`]/\\&/g'):\$PATH\""
    case $shell in
        zsh) profile=${ZDOTDIR:-$home}/.zshrc ;;
        bash)
            case $system in
                macos) profile=$home/.bash_profile ;;
                *) profile=$home/.bashrc ;;
            esac
            ;;
        fish)
            profile=${XDG_CONFIG_HOME:-$home/.config}/fish/config.fish
            line="fish_add_path \"$(printf '%s\n' "$dir" | sed 's/[\\"$]/\\&/g')\""
            ;;
        *) profile=$home/.profile ;;
    esac
    shown=$profile
    case $profile in
        "$home"/*) shown="~${profile#"$home"}" ;;
    esac
}

say_line() {
    case $shell in
        zsh | bash | fish) printf '\n`%s` is not in your PATH. Add it to %s:\n' "$dir" "$shown" ;;
        *) printf '\n`%s` is not in your PATH. Add this line to your shell profile (such as %s):\n' "$dir" "$shown" ;;
    esac
    printf '\n  %s\n\n' "$line"
    case $shell in
        zsh | bash) printf 'Then run `source %s` or open a new terminal.\n' "$shown" ;;
        *) printf 'Then open a new terminal.\n' ;;
    esac
}

add_line() {
    if [ -z "${HOME:-}" ]; then
        say_line
    elif [ -f "$profile" ] && grep -Fqx -- "$line" "$profile"; then
        printf '`%s` already adds `%s` to PATH.' "$shown" "$dir"
        [ "$in_path" = yes ] || printf ' Open a new terminal if `kraken` is not found yet.'
        printf '\n'
    elif mkdir -p -- "$(dirname -- "$profile")" && printf '\n%s\n' "$line" >>"$profile"; then
        printf 'Added `%s` to PATH in %s. Open a new terminal to use `kraken`.\n' "$dir" "$shown"
    else
        printf 'Note: could not write to `%s`.\n' "$shown"
        say_line
    fi
}

main "$@"
