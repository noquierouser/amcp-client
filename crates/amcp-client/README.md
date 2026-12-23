# amcp-client

Cliente AMCP asíncrono para [CasparCG Server](https://github.com/CasparCG/server), en Rust.

Es una reimplementación de
[`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection) 7.0.0
de SuperFly.tv. No es una biblioteca oficial de CasparCG ni de SuperFly.tv.

```rust
use amcp_client::{Client, Options};
use amcp_client::command::{Loadbg, Play};
use std::time::Duration;

let client = Client::new(Options::new("127.0.0.1", 5250));
client.wait_connected(Duration::from_secs(10)).await?;

client.execute(Play::new(1, 10).clip("AMB")).await?;
client.execute(Loadbg::new(1, 10, "SIGUIENTE").auto(true)).await?;
```

## Estado

Se hace por etapas, primero para CasparCG 2.5 y después hacia versiones anteriores.

| Etapa | Contenido | Estado |
| --- | --- | --- |
| 1. Base | Conexión, reconexión, lectura de respuestas, emparejamiento por `REQ`/`RES`, tiempos de espera, vigilancia por `PING`, servidor simulado | Hecha |
| 2. Comandos del núcleo | `PLAY`, `LOADBG`, `LOAD`, `PAUSE`, `RESUME`, `STOP`, `CLEAR`, `CALL`, `INFO` (lista, canal y capa), `CINF`, `CLS`, `VERSION`, `PING`, `OSC SUBSCRIBE` y `OSC UNSUBSCRIBE`, comando libre | Hecha |
| 3. Estado por OSC | Receptor aparte | Pendiente |
| 4. `MIXER` de volumen y opacidad, `CG`, `[HTML]`, `route://`, `DECKLINK`, lotes, `ADD` y `REMOVE` | | Pendiente |
| 5. El resto de los comandos | | Pendiente |
| 6. Versiones anteriores a 2.5 | | Pendiente |
| 7. Publicación | | Pendiente |

### Qué está probado y contra qué

- **Sin servidor:** el decodificador de respuestas, el texto de cada comando y la
  lectura de cada respuesta. Incluye los casos de las pruebas del original que
  corresponden a estas dos etapas.
- **Contra el servidor simulado:** emparejamiento de respuestas en desorden,
  tiempos de espera, respuestas fragmentadas, corte de conexión, reconexión,
  caída por falta de `PONG`, cambio de servidor y detección de versión.
- **Contra CasparCG Server 2.5.1 real** (con el escáner de medios 1.4.0, en
  contenedor, dos canales 720p25 sin salidas): todos los comandos de la etapa 2,
  sus errores, 60 comandos simultáneos y la reconexión al reiniciar el servidor.

No está probado contra un servidor real:

- Ninguna versión de CasparCG distinta de 2.5.1. La forma de 2.1 para `PLAY`,
  `LOADBG` y `LOAD` está portada del original, sin servidor 2.1 donde probarla.
- La transición `STING`: solo se prueba el texto que se manda.
- El código `504` de cola llena: solo con el servidor simulado.
- Que el estado por OSC llegue después de `OSC SUBSCRIBE`. El comando responde
  bien, pero el receptor es la etapa 3.

## Diferencias con casparcg-connection

Deliberadas, para un programa que emite las 24 horas:

- **Un error de CasparCG es un error.** Una respuesta 4xx o 5xx llega como
  `Error::Command`, no como una respuesta que hay que revisar.
- **No guarda comandos sin conexión.** Si no hay conexión, el comando falla de
  inmediato con `Error::NotConnected`. El original los deja en cola y los manda
  al reconectar, y un `PLAY` atrasado puede salir al aire a destiempo.
- **Tiempo de espera exacto por comando.** El original revisa cada cierto tiempo
  y puede tardar hasta el doble.
- **Escapa comillas y barras invertidas** en nombres de clip y filtros. El
  original manda el texto tal cual.
- **`PING` es un comando público** y mide el tiempo de respuesta. CasparCG repite
  lo que se le manda después de `PING`, y eso permite reconocer cada respuesta.
- **Lee más respuestas reales:** estados que no terminan en `OK`, `ERROR` o
  `FAILED` (`504 QUEUE OVERFLOW`, `403 OSC SUBSCRIBE BAD PORT`), formatos de
  canal como `PAL` y canales de dos cifras en `INFO`, y un `INFO` de canal sin
  `<mixer>`.
- **Un comando genérico** en vez de un método por comando:
  `client.execute(Play::new(1, 10))`.

Agregados que CasparCG 2.5 tiene y el original no: `OSC SUBSCRIBE` y
`OSC UNSUBSCRIBE`, los parámetros `OUT` y `SEEKABLE`, las transiciones `FADECUT`,
`CUTFADE` y `VFADE`, las direcciones `UP` y `DOWN`, y el código `504`.

## Licencia

MIT. Incluye el aviso de derechos de `casparcg-connection`, de la que es una
obra derivada. Ver `LICENSE`.
