# Overtime

Sistema de playout para televisión comunitaria sobre CasparCG Server. Este
repositorio contiene el código. La documentación del proyecto (dirección,
producto, arquitectura, decisiones y bitácora) vive en la bóveda de Obsidian
`Proyecto Overtime`.

## Qué hay hoy

| Carpeta | Qué es | Estado |
| --- | --- | --- |
| `crates/amcp-client` | Biblioteca en Rust para hablar con CasparCG por AMCP. Reimplementación de `casparcg-connection`. No tiene nada propio de Overtime | Etapas 1 y 2 de siete, ver su README |
| `tools/cargo.sh` | Ejecuta `cargo` dentro de un contenedor, para no depender de tener Rust instalado | |
| `tools/casparcg-test` | Levanta un CasparCG 2.5.1 de pruebas en un contenedor | |

El orquestador de Overtime todavía no existe. Irá como otro paquete dentro de `crates/`.

## Compilar y probar

Con Rust instalado se usa `cargo` directo. Sin Rust, `tools/cargo.sh` hace lo
mismo dentro del contenedor oficial de Rust con podman:

```bash
tools/cargo.sh test
```

Eso corre las pruebas que no necesitan un servidor: las del protocolo, las de
los comandos y las del cliente contra un servidor AMCP simulado.

Las pruebas contra un CasparCG real se piden aparte:

```bash
tools/casparcg-test/casparcg-test.sh start
```

```bash
AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 tools/cargo.sh test --test real_casparcg -- --ignored
```

Las del estado por OSC tienen que correr dentro de la red del contenedor de
CasparCG, porque CasparCG manda el OSC a la dirección desde la que ve llegar la
conexión AMCP. Ahí el puerto de AMCP es el 5250:

```bash
CARGO_NETWORK=container:amcp-client-test AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5250 tools/cargo.sh test --test real_osc -- --ignored
```

```bash
tools/casparcg-test/casparcg-test.sh stop
```

Esas pruebas reproducen, detienen y limpian los canales 1 y 2 del servidor al
que apuntan. Nunca deben apuntar al CasparCG que emite el canal.

## Convenciones

- El código y sus comentarios están en español. Los nombres de tipos y
  funciones están en inglés, como el protocolo y el ecosistema de Rust.
- `cargo fmt` y `cargo clippy --all-targets --all-features -- -D warnings` pasan limpios.
- Todo lo que puede fallar al aire se prueba antes de darse por hecho. Lo que no
  se probó contra un CasparCG real se declara como no probado.
