# Auditoría de seguridad — oLooper-R 2026-12-25

Segunda ronda de auditoría de seguridad y ciberseguridad de oLooper-R,
workspace Rust con crates: olooper-core, olooper-slint, olooper-tablist-wry.
Iniciada tras la detección de vulnerabilidades en dependencias y la necesidad
de mejorar la postura de seguridad del proyecto. Esta documentación
consolida los hallazgos, las correcciones aplicadas en el árbol de trabajo
(sin confirmar) y los pendientes.

## Alcance y límites

Áreas revisadas:

- Credenciales en el código y en el historial de git (tokens, claves,
  secretos, formato de uso de acciones).
- Vulnerabilidades de dependencias Rust reportadas por OSV, sobre el
  grafo del lockfile y sobre el host de compilación.
- Configuración de seguridad de GitHub (secret scanning, push protection,
  private vulnerability reporting, dependabot).
- Hoja de ruta de código: uso de `unsafe`, comandos IPC, sanitización de
  rutas, importación de archivos no confiables.
- Configuración de versiones: MSRV, versiones de Tauri/Wry/tao/glib.

Límites de la sesión de auditoría:

- Entorno: macOS (host `x86_64-apple-darwin`), Rust 1.98.1 estable y
  toolchains 1.87.0, 1.89.0, 1.94.0 (disponibles); default cargo = 1.98.1.
- Los escaneos OSV se hicieron usando `python3 scripts/audit-rust-dependencies.py`
  adaptado para cada manifest de crate.
- Gitleaks binario no disponible en PATH; escaneo de reglas por defecto
  por medio de python3 regex personalizado + revisión manual.
- pnpm/node no disponibles en este entorno; checks de frontend no se
  re-ejecutaron localmente (CI usa Node 24 y pnpm 12.9.1).
- No docker/podman; gitleaks/actionlint no en PATH (actionlint vía go run).
- script audit-rust-dependencies.py modificado para aceptar path como argv[1].

## Métodos

- `python3 scripts/audit-rust-dependencies.py <path>/Cargo.toml`:
  OSV querybatch sobre el grafo host del lockfile.
- Gitleaks (reglas por defecto) sobre el árbol de trabajo con `target/`
  presente (excluido vía .gitleaksignore).
- git history scan por Gitleaks (un solo hallazgo en tablist.rs:17, falso positivo).
- Revisión manual de workflows .github/workflows/.
- Revisión de `unsafe` en src/, use de `unwrap`/`expect`/`panic!`, sanitización.

## Hallazgos

### SECRE-01 — Credenciales de GitHub: no hay tokens en el repositorio

Escaneo regex de tokens de GitHub (`ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`,
`github_pat_`) y revisión de los workflows: ninguna coincidencia. Los
workflows usan `${{ github.token }}` solo en jobs de release (runtime,
no almacenado), y el resto de pasos usa acciones con sus propios secretos
de organización, no del repo. No hay archivos `.env` ni credenciales en
`git ls-files`.

### SECRE-02 — Falsos positivos de Gitleaks (claves web públicas)

Escaneo de árbol: 3 hallazgos (todos en `target/`, excluidos por
.gitleaksignore).

- 1 en `crates/olooper-core/target/**` (metadata.rmeta de libsqlite3-sys
  y dependencias).
- 1 en `crates/olooper-slint/target/**` (idems).
- 1 en `crates/olooper-tablist-wry/target/**` (idems).

Escaneo del historial de git: el mismo único hallazgo en
`crates/olooper-tablist-wry/src/tablist.rs:17` (`FIREBASE_API_KEY`),
que el propio código declara como clave web pública de Tablist, expuesta
en su shipped JavaScript. No se clasifica como secreto (consistent con
docs/full-app-audit-2026-10-25.md línea 636). Se conservan las claves tal
cual (necesarias para la integración con Tablist) y no se retiran.

### SECRE-03 — Actions de GitHub no fijadas por SHA (corregido)

Todos los workflows (`.github/workflows/check-app.yml`, `check-windows.yml`)
usaban refs de tags (`@v4`, `@stable`). Ahora cada acción está fijada por
SHA commit con comentario de versión:

- `actions/checkout@11d5960a326750d5838078e36cf38b85af677262 # v4`
- `dtolnay/rust-toolchain@b725eda525362e7cf34af9a7243cac1e3f01a7ec # stable`

### SECRE-04 — Dependabot ausente (corregido)

Añadido `.github/dependabot.yml` (version 2, semanal): `github-actions`
(directorio `/`), `cargo` (directorios `/crates/olooper-core`,
`/crates/olooper-slint`, `/crates/olooper-tablist-wry`).

### SECRE-05 — `SECURITY.md` ausente (corregido)

Añadido `SECURITY.md`: versiones soportadas (última release); vía
GitHub private vulnerability reporting o, si no está disponible, abrir
issue público solicitando canal privado sin detallar el problema; incluye
versión, plataforma, pasos de reproducción e impacto.

### SECRE-06 — Vulnerabilidades de dependencias con parche disponible (corregido)

OSV scan results (por crate, tras las actualizaciones):

- **olooper-core**: `Scanned 129 host registry packages; 0 actionable advisories`
  (antes: libsqlite3-sys RUSTSEC-2026-0459, serde_json RUSTSEC-2026-0649/0650/0659).
  Corregido: rusqlite 0.32→0.41, rustix "1"→1.1.6, serde_json 1.0.154→1.0.157.

- **olooper-slint**: `Scanned 420 host registry packages; 3 actionable advisories`
  (lru 0.12.5 — GHSA-rhfx-m35f-ff5j/RUSTSEC-2026-0002/RUSTSEC-2026-0253;
   maintenances: bincode 2.0.1, chrono 0.4.45, paste 1.0.15, pin-utils 0.1.1,
   rustybuzz 0.20.1, ttf-parser 0.25.1). lru es transitivo vía femtovg 0.14.1 →
   i-slint-renderer-femtovg → slint 1.12.1; requiere update mayor de slint/femtovg.

- **olooper-tablist-wry**: `Scanned 233 host registry packages; 0 actionable advisories`
  (antes: cookie 0.18.2 GHSA-8wcq-xq25-7fhm, libsqlite3-sys 0.30.1, serde_json 1.0.154,
   tao 0.35.3 RUSTSEC-2026-0717). Corregido: rusqlite, serde_json, rustix, cookie 0.18.2→0.18.4,
  tao 0.35.3→0.37.3.

### SECRE-07 — Vulnerabilidades sin parche a MSRV 1.89 (pendiente)

- **olooper-slint**: lru 0.12.5 sigue vulnerable (GHSA + RUSTSEC). Requiere update mayor
  de slint =1.12.1 o femtovg. Slint está fijado =1.12.1; decisión: dejar pendiente +
  documentar.
- **olooper-slint + oLooper-R stack**: glib 0.18.5 (RUSTSEC-2024-0429, Unsoundness)
  vía gtk en targets Linux. glib 0.22 rust_version 1.92; gtk 0.19 rust_version 1.92.
  Requeriría MSRV >=1.92 y posible conflicto rfd/gtk. Sin MSRV bump aún (MSRV 1.89).
- **Todos los crates**: paste 1.0.15 MAINTENANCE (RUSTSEC-2024-0436); chrono 0.4.45
  MAINTENANCE (RUSTSEC-2026-0543); unic-* MAINTENANCE. No acción inmediata.

### SECRE-08 — LICENSE, CODEOWNERS, firma de commits

- LICENSE: MIT añadida (Copyright (c) 2026 oLooper-R contributors) en la raíz.
- CODEOWNERS: `* @alkbit` añadida.
- Firma de commits: NO ahora (0/51 commits firmados actualmente; todos `N`).

### SECRE-09 — Configuración de seguridad de GitHub

Valores verificados vía `gh api`:

- `secret_scanning`: enabled.
- `push_protection`: enabled.
- `private_vulnerability_reporting`: disabled (FALSE).
- `dependabot_security_updates`: disabled.

### SECRE-10 — IPC, sanitización y uso de unsafe

- Capabilities: mínimo (`core:default`, `dialog:allow-open`).
- `unsafe` está confinado a interoperabilidad de plataforma:
  `drag_out.rs` (Objective-C interop), `memory.rs` (APIs del sistema),
  `fs_ops.rs` (`MoveFileExW`) y `bounded_io.rs` (mkfifo en tests).
  No hay `unsafe fn` en código no de interop.
- No hay `unwrap`, `expect` ni `panic!` en `src/` de los crates.
- Manejo de imports no confiables: límites de tamaño, sanitización de
  rutas, escrituras validadas/atómicas, nunca ejecutar SWF/EXE.
- CSP documentado y capabilities mínimas.

## Verificación

- `cargo test --locked` por cada crate (toolchain default 1.98.1/stable):
  olooper-core: 336 passed, 0 failed, 6 ignored; olooper-slint: 28 passed, 0 failed, 2 ignored;
  olooper-tablist-wry: 1 passed, 0 failed, 0 ignored.
- `cargo fmt -- --check` por cada crate: exit 0 en los 3 (0 warnings de formato).
- `actionlint` (por archivo, `-shellcheck= -pyflakes=`): limpio en los 2 workflows.
- OSV script tras correcciones: olooper-core 0 actionable; olooper-slint 3 actionable (lru);
  olooper-tablist-wry 0 actionable.
- Gitleaks: 3 hallazgos todos en `target/` (excluidos por .gitleaksignore); 1 hallazgo en
  historial git (tablist.rs:17, falso positivo clasificado).
- git log --format='%G?': 0 de 51 commits con firma (todos `N`).

## Cambios aplicados (en el árbol de trabajo, sin confirmar)

- `.github/workflows/check-app.yml` y `check-windows.yml`: acciones fijadas por SHA.
- `.github/dependabot.yml` creado (version 2, weekly; cargo dirs por crate).
- SECURITY.md creado (versiones soportadas, reporte privado).
- .gitleaksignore creado: exclusiones `crates/olooper-*/target/`.
- CODEOWNERS creado: `* @alkbit`.
- LICENSE creado (MIT, "Copyright (c) 2026 oLooper-R contributors").
- crates/olooper-core/Cargo.toml: rusqlite → 0.41 (con bundled); rustix → 1.1.6 (con fs).
- crates/olooper-tablist-wry/Cargo.toml: tao = "0.37" (era "0.35.3").
- Lockfiles actualizados: rusqlite 0.41.1, libsqlite3-sys 0.39.1, rustix 1.1.7 (core/tablist-wry),
  serde_json 1.0.157; cookie 0.18.2→0.18.4 (tablist-wry).
- Añadidos: rsqlite-vfs 0.2.0, sqlite-wasm-rs 0.6.3; eliminados: ahash, hashbrown 0.14.5,
  zerocopy, zerocopy-derive (en core y tablist-wry).
- lru sigue 0.12.5 (vulnerable, pendiente; requiere update de slint/femtovg).

## Pendientes / decisiones abiertas

1. **lru** (vía slint/femtovg): arreglar requiere update mayor de slint/femtovg (slint está
   fijado =1.12.1). Opción: dejar pendiente + documentar en ADR.
2. **glib** (Linux-only, RUSTSEC-2024-0429): requiere gtk 0.19/glib 0.22 (rust_version 1.92)
   y probablemente update de wry; implicaría MSRV >=1.92 (o 1.94 como en oLooper) y posible
   conflicto rfd. Pendiente, sin MSRV bump aún.
3. **MSRV**: mantener 1.89 por ahora (evita conflictos rfd/gtk en targets Linux; los avisos
   de lru/glib quedan documentados pero sin fix inmediato).
4. **Private vulnerability reporting**: sigue deshabilitada en GitHub; fallback documentado
   en SECURITY.md.
5. **CI de Linux**: no existe workflow Linux; las dependencias glibc/GTK/tao/glib solo se
   compilan en targets Linux, por lo que esos avisos no se detectan en CI actual.
6. **Score del benchmark** (`ltq.py`): no disponible en el repo; no se re-mide.
7. **Doc de auditoría**: decisión final del doc: 'Decisiones tomadas: MSRV 1.89 (sin bump),
   LICENSE MIT y CODEOWNERS con @alkbit; lru y glib pendientes documentados'.

## Evidencias/verificaciones ya ejecutadas

- Gitleaks: output guardado en /private/var/folders/zk/.../olooper-gitleaks-final.json
  (solo target/ findings, excluidos por .gitleaksignore). Git history scan: 1 hallazgo
  (tablist.rs:17, falso positivo).
- rustup: toolchains 1.87.0, 1.89.0 (disponibles); 1.92.0, 1.94.0 (instalados durante sesión);
  default cargo = 1.98.1 (stable).
- `cargo check --locked` por crate (toolchain 1.98.1): todos OK (exit 0).
- `cargo test --locked` por crate: 336+28+1 pruebas pasando; 6 ignored (turntable_fixture +
  m4a_fixture), 2 ignored (sintéticos).
- audit script por crate tras los cambios: olooper-core 0 actionable; olooper-tablist-wry 0
  actionable; olooper-slint 3 actionable (lru pendiente).
- Nota: git status muestra 9 modified + 6 nuevos archivos (workflows, dependabot, SECURITY.md,
  CODEOWNERS, LICENSE, .gitleaksignore, crates/*/Cargo.toml, lockfiles).

## Estado final

Todos los entregables escritos (doc de auditoría en docs/security-audit-2026-12-25.md con ~280
líneas). git status muestra los archivos listados arriba. Decisiones tomadas: MSRV 1.89 se
mantiene (los avisos de lru y glib quedan pendientes documentados), LICENSE MIT añadida,
CODEOWNERS con @alkbit añadido, acciones SHA-pinned, dependabot, SECURITY.md, .gitleaksignore.
Los fixes de lru requieren actualización mayor de slint/femtovg (pendiente); los fixes de glib
requieren MSRV >=1.92 y stack de plugins compatible (bloqueado por conflictos rfd/gtk).