#!/usr/bin/env bash
# Construye voidlens_<versión>_amd64.deb a partir de un binario `voidlens` compilado en release.
#
# Uso: packaging/voidlens/build-deb.sh [--binary RUTA] [--out DIRECTORIO]
#
#   --binary RUTA   binario ya compilado (por defecto experiments/gpui-overlay/target/release/voidlens;
#                   si no existe, se compila con `cargo build --release --locked`)
#   --out DIR       directorio de salida (por defecto experiments/gpui-overlay/target/debian)
#
# Usa dpkg-deb cuando está disponible (Debian, Ubuntu, CI). En otras distribuciones monta el
# paquete con `ar` y `tar`, el mismo formato, para poder validarlo sin instalar nada.
#
# Las dependencias de bibliotecas salen de dpkg-shlibdeps cuando existe; si no, se usa una lista
# fija que coincide con lo que el binario enlaza (readelf -d) y lo que carga en ejecución (Vulkan).
# Tesseract no se enlaza: Void Lens lo ejecuta como proceso, así que se declara a mano.
set -euo pipefail
umask 022

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
crate_dir="${repo_root}/experiments/gpui-overlay"
bin_src="${crate_dir}/target/release/voidlens"
out_dir="${crate_dir}/target/debian"
maintainer="${DEB_MAINTAINER:-Nxssie <https://github.com/Nxssie/tennoscope/issues>}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --binary) bin_src=${2:?falta la ruta tras --binary}; shift 2 ;;
    --out) out_dir=${2:?falta el directorio tras --out}; shift 2 ;;
    -h|--help) sed -n '2,16p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "Opción desconocida: $1" >&2; exit 2 ;;
  esac
done

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "${crate_dir}/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "No encuentro la versión en ${crate_dir}/Cargo.toml" >&2; exit 1; }
# Debian ordena 0.2.0~rc1 antes de 0.2.0; con un guion lo trataría como revisión.
deb_version="${version/-/\~}"

if [ ! -x "$bin_src" ]; then
  (cd "$crate_dir" && cargo build --release --locked --bin voidlens)
fi
[ -x "$bin_src" ] || { echo "No es un ejecutable: ${bin_src}" >&2; exit 1; }

mkdir -p "$out_dir"
out_dir="$(cd -- "$out_dir" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
root="${work}/root"

install -Dm755 -s "$bin_src" "${root}/usr/bin/voidlens"
install -Dm644 "${crate_dir}/voidlens.desktop" "${root}/usr/share/applications/voidlens.desktop"
install -Dm644 "${repo_root}/app/src-tauri/icons/128x128.png" \
  "${root}/usr/share/icons/hicolor/128x128/apps/voidlens.png"
install -Dm644 "${crate_dir}/README.md" "${root}/usr/share/doc/voidlens/README.md"
cat >"${root}/usr/share/doc/voidlens/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: voidlens
Source: https://github.com/Nxssie/tennoscope

Files: *
Copyright: Deftera186 and TennoScope contributors
License: GPL-3.0-only
 On Debian systems, the full text of the GNU General Public License version 3
 can be found in /usr/share/common-licenses/GPL-3.
EOF

if command -v dpkg-shlibdeps >/dev/null 2>&1; then
  # dpkg-shlibdeps exige un debian/control en el directorio actual.
  mkdir -p "${work}/shlibs/debian"
  printf 'Source: voidlens\n\nPackage: voidlens\nArchitecture: amd64\n' >"${work}/shlibs/debian/control"
  lib_depends="$(cd "${work}/shlibs" && dpkg-shlibdeps -O "${root}/usr/bin/voidlens" \
    | sed -n 's/^shlibs:Depends=//p')"
else
  # Sin dpkg-shlibdeps, el suelo de glibc sale del símbolo versionado más nuevo que pide el binario.
  glibc="$(objdump -T "${root}/usr/bin/voidlens" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' \
    | sort -Vu | tail -1)"
  lib_depends="libc6 (>= ${glibc}), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0"
fi
# libvulkan1 se carga con dlopen (blade/ash), así que dpkg-shlibdeps no lo ve.
depends="${lib_depends}, libvulkan1, tesseract-ocr, tesseract-ocr-eng"
installed_size="$(du -sk --apparent-size "$root" | cut -f1)"

install -d "${root}/DEBIAN"
cat >"${root}/DEBIAN/control" <<EOF
Package: voidlens
Version: ${deb_version}
Architecture: amd64
Maintainer: ${maintainer}
Installed-Size: ${installed_size}
Depends: ${depends}
Recommends: tesseract-ocr-spa, mesa-vulkan-drivers | vulkan-icd
Section: games
Priority: optional
Homepage: https://github.com/Nxssie/tennoscope
Description: Warframe relic reward overlay and Prime collection (X11/XWayland)
 Void Lens reads Warframe's EE.log and the reward screen with Tesseract OCR and
 shows platinum and ducat prices under each card, plus a local collection of
 Prime parts. Linux only, on X11 or XWayland; native Wayland is not supported.
 Unofficial, not affiliated with or endorsed by Digital Extremes.
EOF

deb="${out_dir}/voidlens_${deb_version}_amd64.deb"
if command -v dpkg-deb >/dev/null 2>&1; then
  dpkg-deb --root-owner-group -Zxz --build "$root" "$deb" >/dev/null
else
  epoch="${SOURCE_DATE_EPOCH:-$(git -C "$repo_root" log -1 --format=%ct 2>/dev/null || echo 0)}"
  tar_opts=(--sort=name --owner=0 --group=0 --numeric-owner --mtime="@${epoch}" --format=gnu)
  (cd "${root}/DEBIAN" && tar "${tar_opts[@]}" -cJf "${work}/control.tar.xz" ./control)
  (cd "$root" && tar "${tar_opts[@]}" --exclude=./DEBIAN -cJf "${work}/data.tar.xz" .)
  printf '2.0\n' >"${work}/debian-binary"
  rm -f "$deb"
  # El orden de los miembros es parte del formato .deb.
  (cd "$work" && ar -rcD "$deb" debian-binary control.tar.xz data.tar.xz)
fi

echo "$deb"
