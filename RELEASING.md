# Publicar una versión de Void Lens

[Void Lens CI](.github/workflows/voidlens-ci.yml) solo se lanza a mano: `gh workflow run voidlens-ci.yml`.
Un tag `voidlens-vX.Y.Z` ejecuta [Void Lens release](.github/workflows/voidlens-release.yml), que compila,
prueba y deja un **borrador** de release. Nada es público hasta que lo publicas a mano.

## Versión

- Estable: `X.Y.Z` en `experiments/gpui-overlay/Cargo.toml`, tag `voidlens-vX.Y.Z`.
- Candidata: misma versión base en `Cargo.toml` (o `X.Y.Z-rc1`), tag `voidlens-vX.Y.Z-rc1`. El
  workflow la marca como prerelease. Las candidatas no van a los PKGBUILD.

El workflow rechaza un tag que no coincida con la versión del crate.

## Preparar

1. Parte de un `main` limpio y con Void Lens CI en verde en ese commit.
2. Sube `version` en `experiments/gpui-overlay/Cargo.toml` y regenera su lock sin actualizar
   dependencias (GPUI y `libc` están fijados):

   ```sh
   cd experiments/gpui-overlay
   cargo update --workspace --offline
   git diff Cargo.lock   # solo debe cambiar la versión de voidlens
   ```

3. Comprueba en local lo mismo que CI:

   ```sh
   cargo fmt --check
   cargo clippy --locked --all-targets -- -D warnings
   cargo test --locked
   cargo build --locked --release --bin voidlens
   cd ../..
   packaging/voidlens/make-tarball.sh experiments/gpui-overlay/target/release/voidlens /tmp/voidlens-dist
   packaging/voidlens/build-deb.sh --out /tmp/voidlens-dist
   ```

4. Revisa que el README de Void Lens, los fixtures y las notas no lleven identificadores de jugador,
   secretos, correos personales ni rutas de tu equipo.
5. Commit (`chore(voidlens): release X.Y.Z`), merge a `main` y espera a Void Lens CI en ese commit.

## Etiquetar

```sh
git tag -a voidlens-vX.Y.Z -m "Void Lens X.Y.Z" <commit-de-main>
git push origin voidlens-vX.Y.Z
```

No muevas un tag ya publicado: si algo sale mal, sube la versión.

## Verificar el borrador

Espera a que termine *Void Lens release* en el tag. Una ejecución verde en otro commit no vale.

- Título `Void Lens X.Y.Z`, tag y commit correctos; prerelease solo si el tag lleva sufijo.
- Assets: `voidlens-x86_64-linux.tar.gz`, `voidlens-x86_64-linux.tar.gz.sha256` y
  `voidlens_X.Y.Z_amd64.deb`. Los dos primeros son el contrato con el actualizador: mismo nombre
  siempre.
- Descárgalos con acceso autenticado (un borrador no tiene URL pública) y comprueba:

  ```sh
  gh release download voidlens-vX.Y.Z --dir /tmp/voidlens-check
  cd /tmp/voidlens-check
  sha256sum --check voidlens-x86_64-linux.tar.gz.sha256
  tar -tzf voidlens-x86_64-linux.tar.gz        # un directorio voidlens-x86_64-linux/ con 5 archivos
  tar -xzf voidlens-x86_64-linux.tar.gz && ./voidlens-x86_64-linux/voidlens --help
  objdump -T voidlens-x86_64-linux/voidlens | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1   # ≤ 2.35
  ```

- Arranca el binario descargado en una sesión X11 o XWayland: la colección abre y la demo del
  overlay muestra las tarjetas `PRUEBA`.
- Instala el `.deb` en un Ubuntu 22.04 o Debian 12 limpio (contenedor o VM): APT debe traer
  `tesseract-ocr` y `tesseract-ocr-eng`.
- Sustituye las notas generadas por un resumen para jugadores con enlace a
  [packaging/voidlens/README.md](packaging/voidlens/README.md#plataformas) (plataformas y límites).

Publica solo cuando todo lo anterior pase. Después comprueba que las URL públicas de los assets
responden:

```sh
curl -fsIL https://github.com/Nxssie/tennoscope/releases/download/voidlens-vX.Y.Z/voidlens-x86_64-linux.tar.gz
```

## Después de publicar (solo estables)

Actualiza los PKGBUILD de Arch y CachyOS contra los archivos ya públicos:

```sh
packaging/voidlens/update-pkgbuild-sums.sh X.Y.Z
# pkgrel=1 en ambos si la versión cambió
(cd packaging/voidlens && makepkg --printsrcinfo >/dev/null)
(cd packaging/voidlens/bin && makepkg --verifysource)
```

El script comprueba el tarball contra su `.sha256` antes de fijar los hashes. Commit
(`chore(voidlens): pin PKGBUILDs to X.Y.Z`) a `main`.

## Retirar una versión

Quita la release o márcala como prerelease para que el actualizador deje de ofrecerla, apunta qué
versión era y publica la corrección con una versión nueva. Borrar la release no retira los binarios
ya descargados. Conserva el tag como registro de lo que se publicó.
