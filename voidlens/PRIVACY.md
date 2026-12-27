# Privacidad y flujo de datos de Void Lens

Qué lee Void Lens, a dónde se conecta, qué envía y qué guarda. Describe el comportamiento del
código de este repositorio; si algo de aquí no coincide con el código, el error es de este
documento y se agradece un issue.

Void Lens no tiene telemetría, analítica ni servidor propio. No escribe en la memoria ni en los
archivos de Warframe, no inyecta código y no automatiza acciones en el juego.

## Qué lee cada nivel de acceso

El acceso se elige al primer arranque y se cambia en **Ajustes**. Hasta confirmarlo no se lee
nada del juego.

| | Compañero | Overlay | Completo |
|---|:-:|:-:|:-:|
| Colección, precios y mercado | sí | sí | sí |
| Presencia del proceso de Warframe | — | sí | sí |
| `EE.log` (solo lectura) | — | sí | sí |
| Captura de la ventana del juego y OCR, en local | — | sí | sí |
| Memoria del proceso (solo lectura) | — | — | sí |
| Inventario desde `mobile.warframe.com` | — | — | sí |

### `EE.log`

El registro que escribe el propio juego. Se abre en solo lectura y se siguen las líneas nuevas:
pantalla de recompensas, kiosco de ducados, carga de misión, nodo elegido y reliquias de la squad.
Nunca se sube a ningún sitio.

### Captura y OCR

Cuando el registro anuncia la pantalla de recompensas o el kiosco, se captura la ventana del juego
y Tesseract lee los nombres en la máquina. Los recortes son PNG temporales en `$TMPDIR` que se
borran en release. No se guardan capturas. Si una tarjeta no se identifica, el registro guarda el
texto que leyó Tesseract de su título, nada más.

### Memoria del proceso y sincronización del inventario (solo Completo)

1. Void Lens lee en solo lectura (`process_vm_readv`) regiones de la memoria del proceso de
   Warframe para encontrar el ID de cuenta y el nonce de la sesión actual. En Linux requiere
   `kernel.yama.ptrace_scope=0`.
2. Con ellos hace una única petición `GET` a `https://mobile.warframe.com/api/inventory.php`. No
   sigue redirecciones y rechaza cualquier otro host o esquema.
3. Decodifica la respuesta: objetos y cantidades, afinidad (maestría), fundición y
   configuraciones del arsenal.

**Cuándo ocurre:** una sola vez por sesión del juego, al detectar un proceso de Warframe nuevo, y
cuando el jugador pulsa **Sincronizar** o activa el acceso Completo con el juego abierto. Elegir un
nodo, cargar una misión o terminarla no vuelve a leer el juego.

**Qué no ocurre:** el ID de cuenta y el nonce solo viven en memoria, en un tipo que no se imprime
(`[REDACTED]`) y que se borra al liberarse. No se escriben en disco, en el registro ni en los
informes de Diagnóstico. Los errores de red se descartan sin guardar la URL, que es donde viaja el
nonce.

## Conexiones de red

| Destino | Para qué | Qué envía |
|---|---|---|
| `www-static.warframe.com` | Estadísticas semanales de Rivens para PC al abrir la pestaña | Nada del jugador |
| `api.warframestat.us` | Catálogo de objetos y, al abrir Varzia en Reliquias, su calendario | Nada del jugador |
| `drops.warframestat.us` | Tablas oficiales de drops de DE para el Códice, al abrir la pestaña (se guardan en `catalog/codex-1.json` y se renuevan tras 3 días); las búsquedas son locales | Nada del jugador |
| `wiki.warframe.com` | Armas distintivas y variantes Prime para el filtro de Rivens; en el Códice, la sección de obtención del objeto que abras (solo en memoria) | Nombre del objeto abierto en el Códice |
| `docs.google.com` | La hoja comunitaria Rolls & Resources, exportada como CSV, con las tiradas recomendadas | Nada del jugador |
| `overframe.gg` (API no documentada) | Tier lists de la comunidad una vez al día y, al abrir las recomendaciones de un Riven, las builds más votadas de esa arma; al pedir una recomendación en Builds, las de ese warframe | Nombre del arma o del warframe |
| `tome-wyrm.github.io` | Tabla pública de armas y copia de Rolls & Resources si la hoja no responde | Nada del jugador |
| `raw.githubusercontent.com` (WFCD) | Reliquias, nodos del mapa estelar y miniaturas | Nada del jugador |
| `relics.run` | Resumen diario de precios | Nada del jugador |
| `api.warframe.market` | Precios, órdenes, historial y, al abrir las recomendaciones de un Riven, las subastas de Rivens de esa arma | Nombres de objetos o de arma; con cuenta vinculada, el token y tus órdenes. Tu tirada no se envía: se compara en local |
| `ws.warframe.market` | Presencia en el mercado | Solo con cuenta vinculada y la presencia activada |
| `warframe.market/static` | Miniaturas, descargadas una vez | Nada del jugador |
| `mobile.warframe.com` | Inventario | ID de cuenta y nonce, solo con acceso Completo |
| `api.github.com` | Aviso de versiones nuevas | Nada del jugador; se desactiva en Ajustes |

En reposo, sin la presencia de warframe.market activada, Void Lens no mantiene conexiones abiertas.

## Qué guarda en disco

- **Rivens** en `rivens.json` con fecha de la sincronización, clase, rango, arma, nombre de la imagen, ciclos, maestría, polaridad,
  atributos y valores estimados. Se extraen del inventario ya recibido, sin guardar identificadores de instancia.
  `weekly-rivens.json` contiene las estadísticas públicas y se reutiliza durante 24 horas.
  `prime-watch.json` conserva la última lista pública de candidatas Prime. Al abrir o refrescar Rivens se revisa si han pasado 24 horas. Se muestran hasta cuatro Warframes por antigüedad de lanzamiento, sin fecha prevista ni confirmación oficial.
  `riven-guide.json` guarda las recomendaciones de Rolls & Resources (Megrim, Valkyrial y Lia), leídas de la hoja comunitaria o, si no responde, de la copia de [Riven Calculator](https://tome-wyrm.github.io/riven-calculator-site/), con la tabla de armas de esta. Se revisan al abrir o refrescar Rivens tras 24 horas. Las subastas de warframe.market no se guardan en disco.
  `overframe-tiers.json` guarda las tier lists públicas de Overframe y se renueva tras 24 horas; las builds de cada arma solo se guardan en memoria durante la sesión. `overframe-frames.json` guarda el perfil de stats de las builds más votadas de cada warframe para el que pidas una recomendación, y se renueva tras 7 días. Las comparaciones y probabilidades se calculan localmente.

Todo en `${XDG_DATA_HOME:-~/.local/share}/voidlens`. Void Lens deja la carpeta con permisos
`700` en cada arranque, así que otros usuarios del equipo no pueden entrar en ella. La lista completa de archivos está en el
[README](README.md#datos-y-caché).

- **Inventario sincronizado** y un historial de sincronizaciones (fecha, origen y número de
  objetos) en `voidlens.sqlite3`.
- **Configuraciones del arsenal** de la última sincronización en `loadouts.json`, y las reglas
  fijadas por tipo de misión en `loadout-rules.json`.
- **Builds de los warframes** de la última sincronización en `game-builds.json`: los mods, rangos,
  formas y reactor de cada configuración, para importarlas en Builds. Se extraen del inventario ya
  recibido, sin identificadores de instancia. Las builds del editor van en `builds.json`.
- **Colección, precios y catálogos** en caché.
- **Registro** en `logs/voidlens.log`: eventos de la app, nodos, resultados del OCR y recuentos.
  Sin ID de cuenta, nonce ni token.
- **Token de warframe.market**, si vinculas la cuenta, en el llavero del sistema; sin servicio de
  secretos, en `voidlens.sqlite3`. Diagnóstico indica cuál de los dos se usa. El correo y la
  contraseña no se guardan.

Borrar esa carpeta elimina todo lo que Void Lens guarda.

## Informes de Diagnóstico

Los informes que genera **Diagnóstico** contienen la versión, la fecha, el nivel de acceso, los
ajustes que cambian lo que se lee, el estado de cada subsistema y los últimos avisos del registro,
ya depurados. No incluyen el ID de cuenta, el nonce, el token ni el inventario, y solo salen
de la máquina si el jugador los copia o los adjunta.
