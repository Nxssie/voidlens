#!/usr/bin/env bash
# Empaqueta un binario `voidlens` ya compilado en el tarball de release:
#
#   voidlens-x86_64-linux.tar.gz          (contrato con el actualizador: no cambies el nombre)
#   voidlens-x86_64-linux.tar.gz.sha256   (formato de `sha256sum`: "<hex>  voidlens-x86_64-linux.tar.gz")
#
# Contenido, bajo un único directorio raíz `voidlens-x86_64-linux/`:
#
#   voidlens            binario (0755)
#   voidlens.desktop    lanzador (Exec=voidlens, Icon=voidlens)
#   voidlens.png        icono 128x128
#   LICENSE          GPL-3.0-only
#   README.md        README de Void Lens
#
# Uso: packaging/voidlens/make-tarball.sh RUTA_AL_BINARIO DIRECTORIO_DE_SALIDA
set -euo pipefail
umask 022

if [ "$#" -ne 2 ]; then
  echo "Uso: $0 RUTA_AL_BINARIO DIRECTORIO_DE_SALIDA" >&2
  exit 2
fi

bin_src=$1
out_dir=$2
repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
name=voidlens-x86_64-linux
asset="${name}.tar.gz"

[ -x "$bin_src" ] || { echo "No es un ejecutable: ${bin_src}" >&2; exit 1; }
for path in \
  "${repo_root}/experiments/gpui-overlay/voidlens.desktop" \
  "${repo_root}/app/src-tauri/icons/128x128.png" \
  "${repo_root}/LICENSE" \
  "${repo_root}/experiments/gpui-overlay/README.md"; do
  [ -f "$path" ] || { echo "Falta ${path}" >&2; exit 1; }
done

mkdir -p "$out_dir"
out_dir="$(cd -- "$out_dir" && pwd)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

# -s quita la tabla de símbolos (unos 8 MiB menos en el binario de release).
install -Dm755 -s "$bin_src" "${stage}/${name}/voidlens"
install -Dm644 "${repo_root}/experiments/gpui-overlay/voidlens.desktop" "${stage}/${name}/voidlens.desktop"
install -Dm644 "${repo_root}/app/src-tauri/icons/128x128.png" "${stage}/${name}/voidlens.png"
install -Dm644 "${repo_root}/LICENSE" "${stage}/${name}/LICENSE"
install -Dm644 "${repo_root}/experiments/gpui-overlay/README.md" "${stage}/${name}/README.md"

# Archivo reproducible: orden, dueño y fechas fijos. SOURCE_DATE_EPOCH lo fija CI con la fecha
# del commit; en local cae a la del último commit o, sin git, a 0.
epoch="${SOURCE_DATE_EPOCH:-$(git -C "$repo_root" log -1 --format=%ct 2>/dev/null || echo 0)}"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@${epoch}" \
  --format=gnu -C "$stage" -cf - "$name" | gzip -n -9 >"${out_dir}/${asset}"

(cd "$out_dir" && sha256sum "$asset" >"${asset}.sha256")

echo "${out_dir}/${asset}"
echo "${out_dir}/${asset}.sha256"
