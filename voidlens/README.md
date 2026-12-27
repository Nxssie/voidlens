# Void Lens: overlay y colección (GPUI)

Herramienta nativa para Linux, escrita con GPUI, derivada de TennoScope. Reutiliza los crates de
`crates/` (núcleo, inventario, mercado, presencia).
El binario `voidlens` es la app principal: abre la colección y ofrece la prueba del
overlay. La demo reproduce `tests/fixtures/reward-screen-es-4p-rescaled.png`,
una captura de prueba anonimizada incluida en el repositorio, y marca las tarjetas
como `PRUEBA`. El overlay real aparece al detectar la pantalla de recompensas en
`EE.log`.

## Requisitos

- Linux con X11 o XWayland. Wayland nativo no está soportado: si existen
  `WAYLAND_DISPLAY` y `DISPLAY`, el programa se relanza sin `WAYLAND_DISPLAY`.
- Rust con el toolchain del repositorio (`rust-toolchain.toml`, 1.97.1). No
  actualices las dependencias: `Cargo.toml` fija GPUI 0.2.2 y `libc` 0.2.186.
- Warframe en Steam/Proton (app `230410`) para el overlay real. La colección y la
  demo no necesitan una partida en curso.
- GPUI enlaza X11/Wayland, xkbcommon, Fontconfig/FreeType y Vulkan; además usa
  `clang` para bindgen. En Debian/Ubuntu:

  ```sh
  sudo apt install build-essential pkg-config clang libxkbcommon-dev \
    libxkbcommon-x11-dev libwayland-dev libxcb1-dev libfontconfig-dev \
    libfreetype-dev libvulkan1 mesa-vulkan-drivers
  ```

  En Fedora/Arch cambian los nombres (`libxkbcommon-devel`, `wayland-devel`,
  `libxcb-devel`, `fontconfig-devel`, `freetype-devel`, `vulkan-icd-loader`,
  `mesa`, `clang`).
- Tesseract con los modelos `eng` y `spa`. El lector usa `spa+eng` cuando ambos
  existen y el cliente está en español; sin `spa` intenta leer en inglés.

  ```sh
  sudo apt install tesseract-ocr tesseract-ocr-eng tesseract-ocr-spa
  sudo dnf install tesseract tesseract-langpack-eng tesseract-langpack-spa
  sudo pacman -S tesseract tesseract-data-eng tesseract-data-spa
  ```

## Uso

```sh
cd voidlens
cargo run --locked
```

La app abre la colección y su botón de prueba lanza la demo del overlay. El
overlay real muestra precio en platino y ducados bajo cada tarjeta; los precios
en vivo se consultan a warframe.market y las tarjetas no roban foco ni clics.

Usa **Ctrl + 1** a **Ctrl + 5** para ir a Inventario, Mercado, Arsenal, Reliquias o Rivens,
respectivamente. Al estrechar la ventana, las secciones pasan de la barra lateral a la fila
superior. Inventario abre en **Tengo** y conserva la selección al cambiar de sección.
**Filtros** agrupa el dominio, el comercio, el equipamiento, el rango y el precio mínimo.

**Inventario** reúne en una pestaña las piezas Prime de tu colección y todo lo demás que leyó
la última sincronización: mods, arcanos, armas, recursos… Arriba eliges qué ver:
**Duplicados** (se reserva una copia de cada objeto; los recursos y las reliquias no cuentan),
**Tengo**, **Me falta** o **Todo**, y las categorías lo acotan. La ficha de cada objeto con precio
enseña su historial, un consejo de venta y el botón para publicarlo en warframe.market.
Sin acceso Completo, las piezas Prime se cuentan a mano: pulsa + o − para cambiar una cantidad;
con acceso Completo la cantidad viene de la sincronización. Escribe el nombre en inglés para filtrar,
usa las flechas para seleccionar y Esc para limpiar. El historial compara la
media de los últimos siete días con la de los 23 días anteriores. Los consejos
son estimaciones. El historial se guarda seis horas. **Actualizar** vuelve a
leer las cantidades y las cachés.

Al primer arranque se elige el **acceso**, y nada se lee de Warframe hasta confirmarlo:

- **Compañero**: no lee nada del juego. Colección, precios y mercado siguen disponibles.
- **Overlay**: añade la presencia del proceso, las líneas de recompensa de `EE.log`, el OCR de
  la pantalla de recompensas y el kiosco de ducados.
- **Completo**: añade la sincronización del inventario. Lee de la memoria del juego, en solo
  lectura, el ID de cuenta y un nonce, y con ellos descarga el inventario de
  `mobile.warframe.com`. Requiere `ptrace_scope` 0 (`sudo sysctl kernel.yama.ptrace_scope=0`).
  Se lee una sola vez por sesión del juego, al detectar el proceso, y cuando pulsas
  **Sincronizar**. Elegir un nodo, cargar una misión o terminarla no vuelve a leer el juego: las
  recompensas de la sesión aparecen en la siguiente sesión o con una sincronización manual.

**Mercado** vincula una cuenta
de warframe.market para ver, crear, editar y retirar órdenes y fijar la presencia.
**Diagnóstico** resume cada subsistema y genera un informe sin datos personales; **Ajustes** y
**Acerca de** completan la app, con aviso de versiones nuevas.

**Arsenal** lista tus configuraciones guardadas (se leen del inventario al sincronizar) y cuál
usas en cada tipo de misión, solo y contra cada facción. La fijas a mano; las reglas aprendidas
en versiones anteriores se conservan, pero ya no se aprenden nuevas porque el juego se lee una vez
por sesión y al cargar una misión no se sabe qué llevas. Al elegir un nodo, una franja sobre el
juego que deja pasar los clics te dice cuál toca si no llevas la equipada al sincronizar. Void Lens nunca cambia tu
configuración. Los nombres y facciones de los nodos salen de la tabla `solNodes.json` de WFCD.

**Reliquias** valora cada reliquia del inventario: lo que paga de media en platino y en ducados,
su mejor recompensa, lo que ganaría de media refinada a radiante y lo que vale venderla. Las
probabilidades salen de la tabla de reliquias de WFCD y los precios de la misma tabla diaria que
el inventario. Al cargar una fisura, el **pool de la squad** (se apaga en Ajustes) enseña unos
segundos sobre el juego las cinco mejores recompensas de las reliquias que ha cargado la squad,
con la probabilidad de que salga cada una y lo que vale de media la mejor carta. `voidlens --relics`
imprime lo mismo en la terminal.

Dentro de Reliquias, **Varzia** enseña las que vende ahora por Aya con las piezas que te faltan de
cada una, hasta cuándo están, qué viene después y el historial de rotaciones; abre una para ver sus
reliquias. No se sabe qué llevaron los eventos Last Chance, así que no salen en el historial.
`voidlens --varzia` lo imprime en la terminal.

Solo corre una copia por carpeta de datos: abrir Void Lens otra vez trae al frente la ventana que
ya estaba abierta.

### Rivens

En **Mis Rivens**, selecciona una ficha para abrir el inspector. Las flechas recorren la galería,
**/** enfoca la búsqueda y **F** filtra las fusiones. Si tienes otra copia de la misma arma,
pulsa **C** para comparar sus atributos y elegir la segunda copia. **Esc** cierra la comparación
o limpia la búsqueda. La diferencia se calcula de izquierda a derecha (izquierda menos derecha)
y se expresa en puntos porcentuales cuando ambos valores son porcentajes.

La galería permite ordenar por rango, popularidad o mediana semanal. Los inventarios antiguos
agrupan copias por clase y rango hasta la próxima sincronización. Las ilustraciones y la disposición
proceden del catálogo WFCD. Los valores estimados usan el rango del mod, la disposición del arma
base y los [coeficientes de RivenParser](https://github.com/calamity-inc/warframe-riven-info/blob/senpai/RivenParser.js).
Si falta un coeficiente, solo aparece el nombre del atributo. **Ventas PC** consulta las
[estadísticas de DE](https://www-static.warframe.com/repos/weeklyRivensPC.json) por arma y por
presencia de ciclos. El índice de popularidad es relativo. Los precios agrupan tiradas distintas.

La **Guía de fusiones** muestra qué pares admite la fusión de atributos de cada Riven y qué resultado produce cada par.
La lista personal sugiere combinaciones cuando reconoce los atributos. **Transmutación** cuenta
lotes teóricos de cuatro de una clase sin descontar equipados ni consumibles. Confirma la
compatibilidad en el juego. Void Lens no modifica los mods.

### Steam y `VOIDLENS_EE_LOG`

El watcher busca `EE.log` en las rutas habituales de Steam y en la de Flatpak:

```text
~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log
~/.steam/steam/steamapps/compatdata/230410/...
~/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata/230410/...
```

Para otra biblioteca de Steam o un prefijo de Wine distinto:

```sh
VOIDLENS_EE_LOG=/ruta/a/EE.log cargo run --locked
```

La variable solo cambia la ruta del log; no activa ni configura la captura.

### Comandos

```sh
voidlens --help
voidlens --capture-check
voidlens --replay-check
voidlens --prices
voidlens --catalog
voidlens --import /ruta/inventory.sqlite3
voidlens --set "Ash Prime Neuroptics" 2
```

- `--replay-check` recorre la prueba de OCR y precios sin abrir ventanas.
- `--capture-check` captura la ventana visible de Warframe en X11, comprueba que
  la imagen no está vacía e imprime su tamaño. No ejecuta OCR.
- `--catalog` actualiza las reliquias y los nombres de mercado si ha caducado la caché.
- `--prices` descarga o reutiliza el resumen diario de precios y muestra el número
  de entradas y su fecha.
- `--import RUTA` lee en modo solo lectura una base SQLite con tabla `inventory`
  (`name`, `category`, `quantity`), importa piezas Prime y no modifica el origen.
  Es idempotente: las piezas ya presentes conservan su cantidad.
- `--set NOMBRE CANTIDAD` fija la cantidad de una pieza en la colección local.

### Tests

```sh
cargo test             # rápido; omite los del kiosco
cargo test --release   # incluye los seis del kiosco, que leen fixtures con tesseract en 400 ms
```

Los del kiosco necesitan una build optimizada; en debug quedan ignorados.

### Paquetes

Cada release `voidlens-vX.Y.Z` publica `voidlens-x86_64-linux.tar.gz` (con su `.sha256`) y un `.deb`.
Hay PKGBUILD para Arch y CachyOS (`voidlens` y `voidlens-bin`). Instrucciones y dependencias en
[`packaging/voidlens/README.md`](../../packaging/voidlens/README.md); cómo publicar una versión en
[`RELEASING.md`](../../RELEASING.md).

### Instalación local opcional

```sh
./install-local.sh          # release
./install-local.sh --debug  # debug
```

El script no usa `sudo` y solo instala estos tres archivos:

```text
~/.local/bin/voidlens
${XDG_DATA_HOME:-~/.local/share}/applications/voidlens.desktop
${XDG_DATA_HOME:-~/.local/share}/icons/hicolor/128x128/apps/voidlens.png
```

El icono procede de `assets/icon.png`. El lanzador se instala con
la ruta absoluta del binario. Si KDE no lo muestra aún, cierra sesión o ejecuta
`kbuildsycoca6`.

## Datos y caché

La aplicación usa `${XDG_DATA_HOME:-~/.local/share}/voidlens` (si `XDG_DATA_HOME` es
relativa, se ignora):

```text
voidlens/collection.sqlite3      piezas e historiales de precio en caché
voidlens/collection-prices.json  resumen diario de precios
voidlens/catalog/                catálogo de objetos y reliquias
voidlens/thumbs/                 miniaturas de warframe.market, descargadas una vez
voidlens/settings.json           acceso y ajustes
voidlens/voidlens.sqlite3        inventario sincronizado y estado del mercado
voidlens/logs/voidlens.log       registro de la app; rota a voidlens.log.1 al pasar de 1 MiB
voidlens/reports/                informes de Diagnóstico guardados (los cinco últimos)
voidlens/loadouts.json           configuraciones del arsenal de la última sincronización
voidlens/loadout-rules.json      configuración aprendida y fijada por tipo de misión y facción
voidlens/game-builds.json        builds de cada warframe de la última sincronización, para importar
voidlens/builds.json             builds del editor, una por warframe
voidlens/overframe-frames.json   perfiles de stats de Overframe para las recomendaciones de Builds
voidlens/catalog/sol-nodes.json  nodos del mapa estelar con su facción (se renueva cada semana)
voidlens/catalog/varzia.json     calendario de Varzia (se renueva cada 6 horas al abrirlo)
voidlens/catalog/codex-1.json    tablas de drops del Códice (se renuevan cada 3 días)
```

`VOIDLENS_LOG=debug` (o `trace`, `warn`, `error`) cambia el detalle del registro; por defecto es
`info`. Los avisos y errores también salen por stderr.

Los recortes que se pasan a Tesseract se escriben como PNG temporales en
`$TMPDIR`; en release se borran y no se conservan como datos de la app. En debug
se conserva el recorte de una lectura fallida para diagnosticarla.

## Límites

- Solo X11/XWayland. El overlay usa la extensión Shape y `override_redirect`; el
  apilado y el foco pueden variar según el compositor (probado con KWin).
- El lector espera la pantalla de recompensas (2 a 4 tarjetas) y una ventana de
  validez de 9 segundos. Si el juego no está visible, el HUD tapa los títulos o
  el OCR falla, no hay lectura.
- El OCR cubre lenguajes latinos con nombres traducidos en warframe.market
  (`es`, `fr`, `de`, `it`, `pt`, `pl`) y siempre intenta inglés. Cirílico, CJK y
  otros alfabetos no están soportados.
- Sin acceso Completo, Inventario solo tiene las piezas Prime contadas a mano (y lo que dejó la
  última sincronización); mods, arcanos y recursos llegan con la sincronización.
- Los precios son referencias (resumen diario más la venta más barata de
  warframe.market), no órdenes ni garantías. Requieren red para actualizarse.
- Sin Windows, macOS ni Wayland nativo. El actualizador avisa de versiones nuevas y las
  instala desde las releases de GitHub. Plataformas, Steam Deck y
  Wine con escritorio virtual: [`packaging/voidlens/README.md`](../../packaging/voidlens/README.md#plataformas).

## Privacidad

Lo que Void Lens lee depende del acceso elegido; con **Compañero** no lee nada del juego. El
detalle de qué se lee, a dónde se conecta, qué envía y qué guarda está en [PRIVACY.md](PRIVACY.md).

- `EE.log` se lee en local y no se sube; solo se siguen las líneas de recompensa y del kiosco
  (acceso Overlay o Completo).
- La captura de la ventana de Warframe y el OCR se procesan en la máquina. No se escribe nada
  en el juego.
- Con acceso **Completo** se lee la memoria del proceso, solo para sacar el ID de cuenta y un
  nonce. Con ellos se descarga el inventario de `mobile.warframe.com` y de ningún otro sitio.
  Ni el ID ni el nonce se guardan ni aparecen en los informes.
- Si vinculas warframe.market, el token de la cuenta se guarda en el llavero del sistema; sin
  servicio de secretos, en `voidlens.sqlite3`, y Diagnóstico dice cuál de los dos usa.
  El correo y la contraseña no se guardan.
- Peticiones de red:
  - catálogo de objetos (`api.warframestat.us`) y de reliquias (`raw.githubusercontent.com/WFCD`);
  - resumen de precios (`relics.run`);
  - tablas oficiales de drops para el Códice (`drops.warframestat.us`), al abrir la pestaña, y la
    sección de obtención del wiki (`wiki.warframe.com`) del objeto que abras;
  - API y websocket de warframe.market: nombres, órdenes, historial, miniaturas y, con cuenta,
    tus órdenes y presencia;
  - inventario (`mobile.warframe.com`), solo con acceso Completo;
  - releases de `github.com/Nxssie/voidlens`, si la comprobación de versiones está activa.
- No hay telemetría. El informe de Diagnóstico se copia o guarda solo a mano, sin rutas
  personales, direcciones IP, correos ni secretos.

## Licencia y autoría

GPL-3.0-only; consulta `LICENSE` en la raíz del repositorio. TennoScope es un
proyecto original de Deftera186 y sus colaboradores; Void Lens deriva de ese
código. Proyecto no oficial, no afiliado ni respaldado por Digital Extremes.
