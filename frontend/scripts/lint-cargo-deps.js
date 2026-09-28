#!/usr/bin/env node
// Lint de dependencias Cargo: hace ejecutable el cierre de #35 de la auditoría de
// recursos (docs/AUDITORIA_RECURSOS_2026-09-02.md).
//
// Garantías (ambas fallan el pre-build):
//   (a) una sola versión — las crates de la pila HTTP/TLS (reqwest, rustls,
//       tokio-rustls, hyper-rustls, rustls-native-certs, rustls-webpki,
//       webpki-roots) y las que alineamos con tauri (zip, dirs, dirs-sys) no
//       pueden aparecer con dos versiones en `cargo tree -d`. Así se compilaban
//       rustls 0.22 Y 0.23 (sentry 0.34 + tokio-tungstenite 0.21), dos reqwest,
//       dos zip, dos dirs: 3-6 MB de exe y dos cargadores de root store.
//   (b) ausentes — aws-lc-rs/aws-lc-sys (un SEGUNDO proveedor criptográfico
//       junto a ring: con los dos en el árbol y ninguno instalado,
//       ClientConfig::builder() hace panic en el primer HTTPS; llega si alguien
//       activa `reqwest/rustls` o `sentry/rustls` en vez de `*-no-provider`),
//       clap/clap_lex (los traía la feature `bin` de nnnoiseless), esaxx-rs y
//       symphonia (deps sin un solo call site).
//
// Excepciones de (a): ALLOWED_DUPES perdona duplicados que NO controlamos —
//       pero sólo los que nombra, y sólo tras VERIFICAR el origen con
//       `cargo tree -i`: versión exacta, quién la trae y en qué plataformas.
//       Hoy sólo dirs/dirs-sys fuera de Windows, que entran por auto-launch
//       0.5.0 (`dirs ^4.0` bajo cfg(not(target_os = "windows"))), pineado por
//       tauri-plugin-autostart 2.5.1 — la 3.0.0 es alpha, así que no hay
//       upgrade limpio. Una TERCERA versión, u otra crate trayendo la exenta,
//       vuelve a fallar. El lint se escribió contra el host Windows (#35) y
//       por eso era IMPOSIBLE de pasar en macOS hasta este arreglo.
//
// Corre contra el HOST (cargo tree resuelve la plataforma actual), desde la raíz
// del workspace (Cargo.lock vive ahí y está gitignored). Tarda ~2-4 s con el
// lock al día; si Cargo.toml cambió, cargo resuelve primero (red).
//
// Escape hatch: pnpm run tauri:build:debug:skip-checks
// Corre en run-pre-build-checks.js. Uso manual: node scripts/lint-cargo-deps.js

const { spawnSync } = require('child_process');
const path = require('path');

const REPO_ROOT = path.resolve(__dirname, '..', '..');
const PACKAGE = 'maity-desktop';

// (a) Nombres que sólo admiten UNA versión en el árbol.
const SINGLE_VERSION = [
    'reqwest',
    'rustls',
    'tokio-rustls',
    'hyper-rustls',
    'rustls-native-certs',
    'rustls-webpki',
    'webpki-roots',
    'zip',
    'dirs',
    'dirs-sys',
];

// (b) Nombres que no deben existir en el árbol, con el porqué para el mensaje.
const FORBIDDEN = {
    'aws-lc-rs': 'segundo proveedor criptográfico junto a ring (¿alguien activó `reqwest/rustls` o `sentry/rustls`? usar `*-no-provider`)',
    'aws-lc-sys': 'segundo proveedor criptográfico junto a ring (¿alguien activó `reqwest/rustls` o `sentry/rustls`? usar `*-no-provider`)',
    'clap': 'sin call sites; lo arrastraba la feature `bin` de nnnoiseless (`default-features = false`)',
    'clap_lex': 'sin call sites; lo arrastraba la feature `bin` de nnnoiseless (`default-features = false`)',
    'esaxx-rs': 'dependencia muerta borrada en #35',
    'symphonia': 'dependencia muerta borrada en #35',
};

// Excepciones al chequeo (a). `broughtBy` es el dependiente DIRECTO esperado y
// se comprueba contra el árbol invertido: declarar no basta.
const ALLOWED_DUPES = [
    {
        name: 'dirs',
        version: '4.0.0',
        broughtBy: 'auto-launch',
        onWindows: false,
        why: 'auto-launch 0.5.0 declara `dirs ^4.0` sólo fuera de Windows; lo pinea tauri-plugin-autostart 2.5.1',
    },
    {
        name: 'dirs-sys',
        version: '0.3.7',
        broughtBy: 'dirs',
        onWindows: false,
        why: 'lo arrastra dirs 4.0.0 (ver la exención de arriba)',
    },
];

// Línea de `cargo tree --prefix none`: `nombre vX.Y.Z` + sufijos opcionales
// (`(proc-macro)`, `(https://…)`, `(C:\…)`). Las líneas `[build-dependencies]`
// y las vacías no casan y se ignoran.
const LINE_RE = /^([A-Za-z0-9_.-]+) v(\S+)/;

function cargoTree(extraArgs, prefix = 'none') {
    const args = ['tree', '-p', PACKAGE, '-e', 'normal,build', '--prefix', prefix, ...extraArgs];
    // Mismo patrón que verify-helper-binary.js: en Windows `cargo` se resuelve vía shell.
    const result = spawnSync('cargo', args, {
        cwd: REPO_ROOT,
        encoding: 'utf8',
        shell: process.platform === 'win32',
        maxBuffer: 64 * 1024 * 1024,
    });
    if (result.error) {
        console.error(`[lint-cargo-deps] no se pudo ejecutar cargo: ${result.error.message}`);
        process.exit(2);
    }
    if (result.status !== 0) {
        // Los warnings de "patch/profiles for the non root package will be ignored"
        // (#31) van a stderr con status 0; aquí sólo llega un fallo real.
        console.error(`[lint-cargo-deps] cargo tree falló (exit ${result.status}):`);
        console.error(result.stderr);
        process.exit(2);
    }
    return result.stdout.split(/\r?\n/);
}

function parse(lines) {
    const versions = new Map(); // nombre -> Set<versión>
    for (const line of lines) {
        const m = LINE_RE.exec(line.trim());
        if (!m) continue;
        if (!versions.has(m[1])) versions.set(m[1], new Set());
        versions.get(m[1]).add(m[2]);
    }
    return versions;
}

// Línea de `cargo tree --prefix depth`: `2tauri-plugin-autostart v2.5.1` (sin
// espacio tras el número).
const DEPTH_RE = /^(\d+)([A-Za-z0-9_.-]+) v(\S+)/;

// Dependientes DIRECTOS de una versión concreta = profundidad 1 del árbol
// invertido. Es lo que vuelve auditable una exención.
function directDependentsOf(name, version) {
    const deps = new Set();
    for (const line of cargoTree(['-i', `${name}@${version}`], 'depth')) {
        const m = DEPTH_RE.exec(line.trim());
        if (m && m[1] === '1') deps.add(m[2]);
    }
    return deps;
}

const started = Date.now();
const violations = [];

// (a) Duplicados: `-d` lista sólo los paquetes con más de una versión.
const dupes = parse(cargoTree(['-d', '--depth', '0']));
const exempted = [];
const appliesHere = (exc) => exc.onWindows || process.platform !== 'win32';

for (const name of SINGLE_VERSION) {
    const set = dupes.get(name);
    if (!set || set.size <= 1) continue;

    // Descuenta las versiones exentas, pero sólo si el árbol confirma el origen
    // declarado. Si lo trae otra crate, es una violación distinta (y más grave:
    // significa que la exención dejó de describir la realidad).
    const remaining = new Set(set);
    for (const exc of ALLOWED_DUPES) {
        if (exc.name !== name || !appliesHere(exc) || !remaining.has(exc.version)) continue;
        const direct = directDependentsOf(name, exc.version);
        remaining.delete(exc.version);
        if (direct.size === 1 && direct.has(exc.broughtBy)) {
            exempted.push(`${name} v${exc.version} vía ${exc.broughtBy}`);
        } else {
            violations.push(
                `${name} v${exc.version} está exenta SÓLO si la trae ${exc.broughtBy}, ` +
                `pero hoy la traen: ${[...direct].sort().join(', ') || '(nadie)'}. ` +
                `Revisa ALLOWED_DUPES en este script.`
            );
        }
    }

    if (remaining.size > 1) {
        violations.push(
            `${name} aparece con ${remaining.size} versiones (${[...remaining].sort().join(', ')}). ` +
            `Localiza quién trae cada una con: cargo tree -p ${PACKAGE} -i ${name}@<versión>`
        );
    }
}

// Aviso no fatal: una exención que ya no hace falta es deuda — que se note el
// día que tauri-plugin-autostart 3 salga estable y alinee dirs.
for (const exc of ALLOWED_DUPES) {
    if (!appliesHere(exc)) continue;
    const set = dupes.get(exc.name);
    if (!set || !set.has(exc.version)) {
        console.log(
            `[lint-cargo-deps] AVISO: la exención ${exc.name} v${exc.version} ya no aplica; ` +
            `bórrala de ALLOWED_DUPES.`
        );
    }
}

// (b) Prohibidas: árbol completo.
const all = parse(cargoTree([]));
for (const [name, why] of Object.entries(FORBIDDEN)) {
    const set = all.get(name);
    if (set) {
        violations.push(
            `${name} v${[...set].sort().join(', v')} está en el árbol: ${why}. ` +
            `Quién lo trae: cargo tree -p ${PACKAGE} -i ${name}`
        );
    }
}

const elapsed = ((Date.now() - started) / 1000).toFixed(1);

if (violations.length > 0) {
    console.error(`[lint-cargo-deps] ${violations.length} violación(es) en ${elapsed}s:`);
    for (const v of violations) console.error(`  - ${v}`);
    console.error('');
    console.error('  Contexto: CLAUDE.md § "Dependencias Rust: una sola pila TLS" y #35 de');
    console.error('  docs/AUDITORIA_RECURSOS_2026-09-02.md.');
    process.exit(1);
}

console.log(
    `[lint-cargo-deps] OK: ${all.size} crates en el árbol de ${PACKAGE}, ` +
    `sin duplicados de ${SINGLE_VERSION.join('/')} ni crates prohibidas (${elapsed}s)`
);
if (exempted.length > 0) {
    console.log(`[lint-cargo-deps] duplicados exentos (origen verificado): ${exempted.join('; ')}`);
}
