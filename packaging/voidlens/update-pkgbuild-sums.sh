#!/usr/bin/env bash
# Fija pkgver y sha256sums de los dos PKGBUILD de Void Lens contra una release ya pública.
#
# Uso: packaging/voidlens/update-pkgbuild-sums.sh X.Y.Z
#
# - PKGBUILD (voidlens): descarga el archivo fuente del tag voidlens-vX.Y.Z y calcula su sha256.
# - bin/PKGBUILD (voidlens-bin): descarga voidlens-x86_64-linux.tar.gz y su .sha256 de la release,
#   comprueba que coinciden y fija ambos.
#
# Solo lee de GitHub; no publica nada. Pon pkgrel=1 a mano si cambia la versión.
set -euo pipefail

if [ "$#" -ne 1 ] || ! [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Uso: $0 X.Y.Z  (solo versiones estables; los rc no van a los PKGBUILD)" >&2
  exit 2
fi
version=$1
here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_url="${VOIDLENS_REPO_URL:-https://github.com/Nxssie/tennoscope}"
tag="voidlens-v${version}"
asset=voidlens-x86_64-linux.tar.gz

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fetch() { curl --fail --location --silent --show-error --retry 3 --output "$2" "$1"; }

fetch "${repo_url}/archive/refs/tags/${tag}.tar.gz" "${work}/src.tar.gz"
fetch "${repo_url}/releases/download/${tag}/${asset}" "${work}/${asset}"
fetch "${repo_url}/releases/download/${tag}/${asset}.sha256" "${work}/${asset}.sha256"

(cd "$work" && sha256sum --check --quiet "${asset}.sha256")

src_sum="$(sha256sum "${work}/src.tar.gz" | cut -d' ' -f1)"
bin_sum="$(sha256sum "${work}/${asset}" | cut -d' ' -f1)"
sha_sum="$(sha256sum "${work}/${asset}.sha256" | cut -d' ' -f1)"

# Reescribe pkgver y el bloque sha256sums=(...) completo, aunque ocupe varias líneas.
rewrite() {
  local file=$1; shift
  local sums=$*
  awk -v ver="$version" -v sums="$sums" '
    /^pkgver=/ { print "pkgver=" ver; next }
    /^sha256sums=\(/ {
      skipping = ($0 !~ /\)/)
      print "sha256sums=(" sums ")"
      next
    }
    skipping { if ($0 ~ /\)/) skipping = 0; next }
    { print }
  ' "$file" >"${file}.new"
  mv "${file}.new" "$file"
}

rewrite "${here}/PKGBUILD" "'${src_sum}'"
rewrite "${here}/bin/PKGBUILD" "'${bin_sum}' '${sha_sum}'"

echo "voidlens      ${version}  ${src_sum}"
echo "voidlens-bin  ${version}  ${bin_sum} (tarball), ${sha_sum} (.sha256)"
