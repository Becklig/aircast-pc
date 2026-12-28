#!/usr/bin/env bash
# Construit les paquets de release d'AirCast PC dans dist/.
#
# Variables facultatives :
#   VERSION        version (par défaut : celle de Cargo.toml)
#   NFPM           chemin de nFPM (défaut : nfpm)
#   APPIMAGETOOL   chemin d'appimagetool (défaut : appimagetool)
#   MAKENSIS       chemin de makensis (défaut : makensis)
#   ZIG            chemin de zig (défaut : zig)
#   CARGO_ZIGBUILD commande cargo-zigbuild (défaut : cargo zigbuild)
#   PKG_CONFIG_PATH chemin des fichiers .pc (transmis tel quel)
#
# Options :
#   --linux-only     ne construit pas les paquets Windows
#   --windows-only   ne construit que les paquets Windows
#   --skip-appimage  n'essaie pas de construire l'AppImage

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BUILD_LINUX=1
BUILD_WINDOWS=1
BUILD_APPIMAGE=1
for arg in "$@"; do
    case "$arg" in
        --linux-only) BUILD_WINDOWS=0 ;;
        --windows-only) BUILD_LINUX=0 ;;
        --skip-appimage) BUILD_APPIMAGE=0 ;;
        -h|--help)
            sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "Option inconnue : $arg" >&2
            exit 2
            ;;
    esac
done

if [[ -z "${VERSION:-}" ]]; then
    VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
fi
VERSION="${VERSION#v}"
NFPM="${NFPM:-nfpm}"
APPIMAGETOOL="${APPIMAGETOOL:-appimagetool}"
MAKENSIS="${MAKENSIS:-makensis}"
ZIG="${ZIG:-zig}"
CARGO_ZIGBUILD="${CARGO_ZIGBUILD:-cargo zigbuild}"
export ZIG

DIST="$ROOT/dist"
BUILD="$ROOT/build"
mkdir -p "$DIST" "$BUILD"

say() { printf '\n==> %s\n' "$*"; }
warn() { printf 'AVERTISSEMENT : %s\n' "$*" >&2; }

# ---------------------------------------------------------------------------
# Linux
# ---------------------------------------------------------------------------
if [[ "$BUILD_LINUX" -eq 1 ]]; then
    say "Compilation de l'exécutable Linux (release)"
    cargo build --release --locked
    LINUX_BIN="$ROOT/target/release/aircast-pc"
    [[ -x "$LINUX_BIN" ]] || { echo "Exécutable Linux introuvable : $LINUX_BIN" >&2; exit 1; }

    # --- .deb et .rpm via nFPM --------------------------------------------
    if command -v "$NFPM" >/dev/null 2>&1; then
        say "Construction des paquets .deb et .rpm avec nFPM"
        RESOLVED="$BUILD/nfpm.yaml"
        sed -e "s|\${ROOT}|$ROOT|g" -e "s|\${VERSION}|$VERSION|g" \
            "$ROOT/packaging/linux/nfpm.yaml" > "$RESOLVED"
        "$NFPM" pkg --config "$RESOLVED" --packager deb \
            --target "$DIST/aircast-pc_${VERSION}_amd64.deb"
        "$NFPM" pkg --config "$RESOLVED" --packager rpm \
            --target "$DIST/aircast-pc-${VERSION}-1.x86_64.rpm"
    else
        warn "nFPM introuvable (NFPM=$NFPM) : .deb et .rpm non construits."
    fi

    # --- AppImage ----------------------------------------------------------
    if [[ "$BUILD_APPIMAGE" -eq 1 ]]; then
        if command -v "$APPIMAGETOOL" >/dev/null 2>&1; then
            say "Construction de l'AppImage"
            APPDIR="$BUILD/AppDir"
            rm -rf "$APPDIR"
            mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
                "$APPDIR/usr/share/doc/aircast-pc"
            cp "$LINUX_BIN" "$APPDIR/usr/bin/aircast-pc"
            chmod 0755 "$APPDIR/usr/bin/aircast-pc"
            cp "$ROOT/packaging/linux/AppRun" "$APPDIR/AppRun"
            chmod 0755 "$APPDIR/AppRun"
            cp "$ROOT/packaging/linux/aircast-pc.desktop" "$APPDIR/aircast-pc.desktop"
            cp "$ROOT/packaging/linux/aircast-pc.desktop" "$APPDIR/usr/share/applications/aircast-pc.desktop"
            cp "$ROOT/assets/icon-512.png" "$APPDIR/aircast-pc.png"
            cp "$ROOT/LICENSE" "$APPDIR/usr/share/doc/aircast-pc/LICENSE"
            cp "$ROOT/README.md" "$APPDIR/usr/share/doc/aircast-pc/README.md"
            for pair in "32:icon-32.png" "48:icon-48.png" "64:icon-64.png" \
                        "128:icon-128.png" "256:icon.png" "512:icon-512.png"; do
                size="${pair%%:*}"
                file="${pair#*:}"
                dir="$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps"
                mkdir -p "$dir"
                cp "$ROOT/assets/$file" "$dir/aircast-pc.png"
            done

            # appimagetool peut avoir besoin de ses outils internes ; s'il est
            # extrait (AppRun), APPIMAGE_EXTRACT_AND_RUN n'est pas nécessaire.
            if ARCH=x86_64 NO_STRIP=1 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" \
                --no-appstream "$APPDIR" \
                "$DIST/AirCast-PC-${VERSION}-Linux-x86_64.AppImage"; then
                :
            else
                warn "La construction de l'AppImage a échoué."
            fi
        else
            warn "appimagetool introuvable (APPIMAGETOOL=$APPIMAGETOOL) : AppImage non construite."
        fi
    fi
fi

# ---------------------------------------------------------------------------
# Windows
# ---------------------------------------------------------------------------
if [[ "$BUILD_WINDOWS" -eq 1 ]]; then
    if command -v rustup >/dev/null 2>&1 && ! rustup target list --installed 2>/dev/null | grep -qx 'x86_64-pc-windows-gnu'; then
        say "Ajout de la cible Rust x86_64-pc-windows-gnu"
        rustup target add x86_64-pc-windows-gnu
    fi

    say "Compilation croisée de l'exécutable Windows x64"
    if ! command -v "$ZIG" >/dev/null 2>&1; then
        warn "zig introuvable (ZIG=$ZIG) : paquets Windows non construits."
    else
        # shellcheck disable=SC2086
        $CARGO_ZIGBUILD --target x86_64-pc-windows-gnu --release --locked
        WIN_EXE="$ROOT/target/x86_64-pc-windows-gnu/release/aircast-pc.exe"
        [[ -f "$WIN_EXE" ]] || { echo "Exécutable Windows introuvable : $WIN_EXE" >&2; exit 1; }

        cp "$WIN_EXE" "$DIST/AirCast-PC-${VERSION}-Windows-x64-portable.exe"

        if command -v "$MAKENSIS" >/dev/null 2>&1; then
            say "Construction de l'installateur Windows (NSIS)"
            "$MAKENSIS" -V2 \
                "-DROOT=$ROOT" \
                "-DVERSION=$VERSION" \
                "-DOUTFILE=$DIST/AirCast-PC-${VERSION}-Windows-x64-Setup.exe" \
                "$ROOT/packaging/windows/installer.nsi"
        else
            warn "makensis introuvable (MAKENSIS=$MAKENSIS) : installateur Windows non construit."
        fi
    fi
fi

# ---------------------------------------------------------------------------
# Récapitulatif
# ---------------------------------------------------------------------------
say "Fichiers générés dans dist/"
ls -lh "$DIST"
if [[ -n "$(ls -A "$DIST" 2>/dev/null)" ]]; then
    (
        cd "$DIST"
        find . -maxdepth 1 -type f ! -name 'SHA256SUMS.txt' -printf '%f\n' \
            | LC_ALL=C sort | xargs -r sha256sum > SHA256SUMS.txt
    )
    echo
    echo "Empreintes SHA-256 enregistrées dans dist/SHA256SUMS.txt"
fi
