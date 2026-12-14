# Seguridad

## Cómo informar

Informa de una vulnerabilidad por el canal privado de GitHub:
[Security advisories](https://github.com/Nxssie/voidlens/security/advisories/new). No abras un
issue público para ello.

## Qué entra

- El código de `voidlens/` y `crates/`, y los paquetes que se publican desde este repositorio.
- El manejo de credenciales: el ID de cuenta y el nonce de la sincronización, y el token de
  warframe.market. [`voidlens/PRIVACY.md`](voidlens/PRIVACY.md) describe qué se guarda y qué no.
- El actualizador, que descarga las releases de `github.com/Nxssie/voidlens`.

## Qué no entra

- El riesgo frente a los términos de Warframe de leer la memoria del juego con el acceso Completo.
  Es una decisión del jugador, explicada en el README, no un fallo.

## Versiones con soporte

Solo la última release.
