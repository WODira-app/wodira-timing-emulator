# wodira-timing-protocols

*[Read in English](README.md)*

*Parsers* y codificadores de los formatos de los equipos de cronometraje deportivo: decodificadores, lectores RFID UHF, exportadores y ficheros delimitados. Rust puro, sin E/S y sin *runtime* asíncrono: convierte bytes y líneas en valores con tipo y viceversa. No sabe nada de eventos, resultados ni de ningún servicio de cronometraje concreto.

Es el vocabulario común de [`wodira-timing-emulator`](../wodira-timing-emulator/README.es.md), que codifica las lecturas con él, y de cualquier software que quiera leer esos mismos equipos: lo que escribe el emulador es exactamente lo que interpreta este crate.

> **Licencia:** MIT o Apache-2.0, a tu elección (ver [Licencia](#licencia)).

## Formatos

| Módulo | Formato | Documentación pública |
|---|---|---|
| `race_result` | Protocolo TCP de los decodificadores RACE RESULT System/Active: pasadas separadas por `;` (protocolo 1.0–2.6, 6–20 campos), *push* `#P;`, `PASSINGS`, rangos, `SETPROTOCOL`, `GETMODE`/`STARTOPERATION` | [RACE RESULT KB 19: Decoder TCP/IP](https://www.raceresult.com/en-ca/support/kbexport2?id=19) |
| `ubidium` | *Streams* gRPC de pasadas y de estado de RACE RESULT Ubidium, *keep-alive* `Ping` y `CmdPing`, rutas del modo `TimingServer` (el equipo conecta) y anuncio UDP `Shout` (puerto 3603): mensajes `prost` escritos a mano con los números de campo del SDK, verificados contra las clases generadas del SDK | [RACE RESULT KB 33019: SDK de Ubidium](https://www.raceresult.com/en-us/support/kbexport2?id=33019) |
| `impinj` | Eventos JSON del Impinj IoT Device Interface (`tagInventoryEvent`, `epc`/`epcHex`, `peakRssiCdbm`, `lastSeenTime`) para el *stream* HTTP, MQTT y *webhooks* | [Impinj IoT Device Interface](https://platform.impinj.com/site/docs/reader_api_welcome/) |
| `llrp` | EPCglobal Low Level Reader Protocol 1.0.1/1.1: tramas binarias, parámetros TLV/TV y los mensajes necesarios para lanzar un inventario y recibir lecturas | [Estándar LLRP de GS1](https://www.gs1.org/standards/epc-rfid/llrp) |
| `mylaps` | Exportador TCP/IP de MYLAPS Timing & Scoring: mensajes separados por `@`, `Passing` V2 y `Store` V1, `Pong`/`Ack` | MYLAPS *T&S TCP-IP V2 Protocol* (documento del fabricante) |
| `p3` | Protocolo binario P3 de los decodificadores AMB/MYLAPS: tramas con escape y registros TLV | sin especificación pública; ver las suposiciones en la documentación del módulo |
| `chronotrack` | ChronoTrack Socket Protocol 1 (CTP01): separado por `~`, observaciones `CT01_33`, modos *push* y *pull* | ChronoTrack *Socket Protocol 1* (documento del fabricante) |
| `ipico` | *Stream* ASCII de los lectores Ipico (líneas `aa…` de 36/42 caracteres con LRC, primera/última lectura) | *IPICO Reader Serial Protocol* (documento del fabricante) |
| `timingsense` | Exportación por socket TsV1 de timingsense TSConnector (arrays JSON terminados en `\r`) | timingsense *Socket Export Guide* (documento del fabricante) |
| `delimited` | Texto delimitado configurable (CSV/TSV/`|`/`;`), mapeo de columnas y formatos de hora | — |

Cada módulo documenta su fuente y, si el documento es ambiguo o no existe, la suposición que hace.

## Instalación

Aún no está en crates.io. Úsalo desde el repositorio o como dependencia git:

```toml
[dependencies]
wodira-timing-protocols = { git = "https://github.com/WODira-app/wodira-timing-emulator" }
```

```sh
cargo test -p wodira-timing-protocols
```

## Inicio rápido

```rust
use wodira_timing_protocols::impinj::ImpinjMessage;
use wodira_timing_protocols::race_result::DecoderLine;

// Una línea de un decodificador RACE RESULT (pasada enviada por push).
let line = "#P;2;1000;0000-00-00;12:30:47.000;888;4;-60.000000;c23fef;0;;;;;;;;D-4476";
if let Ok(DecoderLine::PushedPassing(p)) = DecoderLine::parse(line) {
    println!("{} a las {} (antena {:?})", p.code, p.time, p.antenna());
}

// Un evento del Impinj IoT Device Interface (línea del stream HTTP o mensaje MQTT).
let json = r#"{"timestamp":"2026-02-26T17:13:37.432Z","eventType":"tagInventory","tagInventoryEvent":{"epc":"ikUCJA==","antennaPort":3,"peakRssiCdbm":-7400}}"#;
if let Ok(ImpinjMessage::TagInventory { event, tag }) = ImpinjMessage::parse(json) {
    println!("{:?} a las {} ({:?} dBm)", tag.epc_hex(), event.timestamp, tag.peak_rssi_dbm());
}
```

Todos los *parsers* devuelven `Result<_, ParseError>`: una entrada mal formada es un error, nunca un *panic*.

## Diseño

- **Solo formatos documentados.** El significado de cada campo sigue los documentos del fabricante citados en cada módulo. Si no hay documento público (AMB P3), el módulo lo dice y enumera lo que supone.
- **Sin pérdidas cuando se puede.** Los campos opcionales son `Option`; los campos o parámetros desconocidos se saltan, no se rechazan, si el formato lo permite.
- **Simétrico.** Cada formato se puede interpretar y emitir, así que un emulador y un lector comparten una única definición.
- **Sin E/S.** Las utilidades de tramas parten flujos de bytes; *sockets*, puertos serie y ficheros son cosa de quien lo usa.

## Limitaciones

- Solo se modela lo necesario para recibir lecturas (ninguna configuración del lector más allá de lanzar un inventario).
- AMB P3: el algoritmo del CRC y algunos tamaños de campo codificados son suposiciones; al decodificar nunca se rechaza una trama por su CRC.
- Los documentos de los fabricantes no se redistribuyen aquí; pídeselos a ellos.

## Marcas y afiliación

RACE RESULT, Ubidium, Impinj, MYLAPS, AMB, ChronoTrack, Ipico, timingsense, Copérnico y otros nombres son marcas de sus respectivos propietarios. Este proyecto no está afiliado a ninguno de ellos ni cuenta con su respaldo o patrocinio. Las implementaciones de los protocolos se basan en documentación pública y, cuando no existe, en implementaciones interoperables de código abierto; se ofrecen para facilitar la interoperabilidad.

## Licencia

Con licencia, a tu elección, de

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) o <https://www.apache.org/licenses/LICENSE-2.0>)
- licencia MIT ([LICENSE-MIT](LICENSE-MIT) o <https://opensource.org/licenses/MIT>)

Salvo que indiques lo contrario, cualquier contribución que envíes intencionadamente para incluirla en este crate, tal como la define la licencia Apache-2.0, tendrá la doble licencia anterior, sin términos ni condiciones adicionales.

Ver también [CHANGELOG.md](CHANGELOG.md) y [CONTRIBUTING.md](CONTRIBUTING.md).
