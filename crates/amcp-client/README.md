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
| 3. Estado por OSC | Lector de paquetes OSC, receptor UDP y la última foto de cada canal (módulo `osc`) | Hecha |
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
  Del estado por OSC: que llega en cada cuadro tras `OSC SUBSCRIBE`, que sigue
  la reproducción, la pausa, la detención, el relevo de `LOADBG AUTO`, una
  transición y `CLEAR`, que coincide con `INFO`, que un canal con doce capas
  llega repartido en varios paquetes sin perder nada, y que el envío se corta
  con `OSC UNSUBSCRIBE` o al cerrar la conexión AMCP.

No está probado contra un servidor real:

- Ninguna versión de CasparCG distinta de 2.5.1. La forma de 2.1 para `PLAY`,
  `LOADBG` y `LOAD` está portada del original, sin servidor 2.1 donde probarla.
- La transición `STING`: solo se prueba el texto que se manda.
- El código `504` de cola llena: solo con el servidor simulado.
- El OSC con salidas configuradas (el servidor de pruebas no tiene, así que no
  se vieron las rutas de audio ni de salidas), ni con productores que no sean
  archivos de video e imágenes fijas.
- El OSC por la vía de `predefined-client` en la configuración del servidor.

## Estado por OSC

CasparCG publica por OSC el estado completo de cada canal en cada cuadro. El
módulo `osc` lo recibe y mantiene la última foto:

```rust
use amcp_client::command::OscSubscribe;
use amcp_client::osc::{OscReceiver, OscState};

let mut receiver = OscReceiver::bind("0.0.0.0:0").await?;
client.execute(OscSubscribe::new(receiver.port()?)).await?;

let mut state = OscState::new();
loop {
    let received = receiver.recv().await?;
    state.apply(&received.packet);
    if let Some(channel) = state.channel(1) {
        let foreground = channel.layer(10).foreground();
        println!("{:?}, faltan {:?} s", foreground.file_name(), foreground.remaining());
    }
}
```

Cosas que conviene saber:

- CasparCG manda el OSC a la dirección desde la que ve llegar la conexión AMCP.
  Si hay una traducción de direcciones entre medio (por ejemplo, CasparCG en un
  contenedor con el puerto publicado), el OSC no llega.
- La suscripción dura lo que dure la conexión AMCP. Tras una reconexión hay que
  mandar `OSC SUBSCRIBE` otra vez; la biblioteca no lo hace sola.
- Lo que desaparece (una capa limpiada) se retira del estado un cuadro después,
  porque el estado de un canal puede venir repartido en varios paquetes.
- El lector de OSC es propio, hecho a partir de la especificación pública de
  OSC 1.0, sin dependencias nuevas. `casparcg-connection` no trae nada de OSC.

El ejemplo `osc_dump` muestra lo que llega: `cargo run --example osc_dump -- 127.0.0.1 5250`.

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
