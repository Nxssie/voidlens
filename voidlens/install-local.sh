#!/usr/bin/env bash
# Instalación local opcional del prototipo voidlens para el usuario actual.
# No usa sudo y solo escribe voidlens, voidlens.desktop y voidlens.png en el prefijo local del usuario.
set -euo pipefail
umask 022

usage() {
  cat <<'EOF'
Uso: ./install-local.sh [--debug]

  (sin opciones)  compila en release e instala
  --debug         compila en modo debug e instala
  -h, --help      muestra esta ayuda

Instala únicamente:
  ~/.local/bin/voidlens
  ${XDG_DATA_HOME:-~/.local/share}/applications/voidlens.desktop
  ${XDG_DATA_HOME:-~/.local/share}/icons/hicolor/128x128/apps/voidlens.png
EOF
}

mode=release
for arg in "$@"; do
  case "$arg" in
    --debug) mode=debug ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Opción desconocida: $arg" >&2; usage >&2; exit 2 ;;
  esac
done

if [ "$(id -u)" -eq 0 ]; then
  echo "No ejecutes este script con sudo ni como root." >&2
  exit 1
fi
if [ -z "${HOME:-}" ]; then
  echo "Falta HOME." >&2
  exit 1
fi
command -v cargo >/dev/null 2>&1 || {
  echo "Falta cargo. Instala Rust con rustup y vuelve a intentarlo." >&2
  exit 1
}

repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
icon_src="${repo_dir}/../../app/src-tauri/icons/128x128.png"
desktop_src="${repo_dir}/voidlens.desktop"
for path in "$icon_src" "$desktop_src"; do
  [ -f "$path" ] || { echo "Falta ${path}" >&2; exit 1; }
done

cd "$repo_dir"
if [ "$mode" = debug ]; then
  cargo build --target-dir "$repo_dir/target" --locked --bin voidlens
  bin_src="${repo_dir}/target/debug/voidlens"
else
  cargo build --target-dir "$repo_dir/target" --locked --release --bin voidlens
  bin_src="${repo_dir}/target/release/voidlens"
fi
[ -x "$bin_src" ] || { echo "No se generó ${bin_src}" >&2; exit 1; }

data_home="${XDG_DATA_HOME:-${HOME}/.local/share}"
case "$data_home" in
  /*) ;;
  *) data_home="${HOME}/.local/share" ;;
esac
bin_dir="${HOME}/.local/bin"
apps_dir="${data_home}/applications"
icons_dir="${data_home}/icons/hicolor/128x128/apps"

mkdir -p "$bin_dir" "$apps_dir" "$icons_dir"

tmp_bin="$(mktemp "${bin_dir}/.voidlens.XXXXXX")"
tmp_desktop="$(mktemp "${apps_dir}/.voidlens.desktop.XXXXXX")"
cleanup() {
  [ -z "${tmp_bin:-}" ] || rm -f "$tmp_bin"
  [ -z "${tmp_desktop:-}" ] || rm -f "$tmp_desktop"
}
trap cleanup EXIT

# Cita una ruta para Exec= según la especificación de .desktop: escapa los caracteres
# reservados dentro de comillas, luego el escape de cadena y por último los %.
desktop_exec() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//\`/\\\`}
  s=${s//\$/\\\$}
  s=${s//\\/\\\\}
  s=${s//%/%%}
  printf '"%s"' "$s"
}

install -m 755 "$bin_src" "$tmp_bin"
# El lanzador usa una ruta absoluta para no depender de que ~/.local/bin esté en PATH.
# ENVIRON evita que awk -v interprete las barras invertidas de la ruta.
VOIDLENS_EXEC="$(desktop_exec "${bin_dir}/voidlens")" \
  awk '/^Exec=/{print "Exec=" ENVIRON["VOIDLENS_EXEC"]; next} {print}' \
  "$desktop_src" >"$tmp_desktop"
chmod 644 "$tmp_desktop"

mv -f "$tmp_bin" "${bin_dir}/voidlens"
tmp_bin=
mv -f "$tmp_desktop" "${apps_dir}/voidlens.desktop"
tmp_desktop=
install -m 644 "$icon_src" "${icons_dir}/voidlens.png"
trap - EXIT
# La app se llamaba Vigía: retira su binario, lanzador e icono para que no queden dos entradas.
rm -f "${bin_dir}/vigia" "${apps_dir}/vigia.desktop" "${icons_dir}/vigia.png"

echo "Instalado (${mode}):"
echo "  ${bin_dir}/voidlens"
echo "  ${apps_dir}/voidlens.desktop"
echo "  ${icons_dir}/voidlens.png"
echo "Si el menú no lo muestra todavía, cierra sesión o ejecuta kbuildsycoca6."
