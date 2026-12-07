# wodira-timing-emulator

*[Read in English](README.md)*

Emulador determinista de carreras para cronometraje deportivo. Simula a los participantes pasando por las alfombras de cronometraje (asfalto, trail, circuitos de ciclismo, carreras híbridas, triatlón o tu propio recorrido) y emite cada lectura con **los mismos protocolos que usan los equipos reales**: decodificadores, lectores RFID, exportadores y ficheros que crecen línea a línea. Conecta tu software de cronometraje y pruébalo de punta a punta sin hardware.

- Misma semilla, misma carrera: toda simulación es reproducible.
- Reloj virtual: tiempo real, acelerado (`--speed 100`), en pausa y paso a paso.
- Inyección de fallos: ráfagas de salida, rebotes, chips fantasma, cortes de enlace, latencia, registros corruptos y deriva del reloj.
- *Replay* de ficheros grabados respetando sus tiempos.
- Interfaz en inglés y español (`--lang en|es`).

> **Licencia:** MIT o Apache-2.0, a tu elección (ver [Licencia](#licencia)).

## Salidas

Cada salida es `tipo:PUNTO=destino` (`--output`, repetible). Con `*` como punto, la salida sirve todos los puntos. `wodira-timing-emulator run --help` muestra esta misma lista.

| Tipo | Qué emite | Papel | Documentación pública |
|---|---|---|---|
| `rr-tcp` | Protocolo TCP de los decodificadores RACE RESULT System/Active (pasadas separadas por `;`, *push* `#P;`, protocolo 1.0–2.6) | servidor TCP (3601) | [RACE RESULT KB 19: Decoder TCP/IP](https://www.raceresult.com/en-ca/support/kbexport2?id=19) |
| `rr-tcp-client` | Igual, decodificador en modo cliente | conecta al destino | la misma |
| `ubidium` | RACE RESULT Ubidium, gRPC `OpenPassingStream` (inicio por id, número de pasada o referencia; fin por `count`, última pasada o hasta parar) y `OpenStatusStream` (batería, GPS, firmware; actualizaciones parciales), h2c sin TLS. `?shout=<host:puerto>` añade el anuncio UDP `Shout` cada 2 s (`ubidium:FINISH=0.0.0.0:50051?shout=255.255.255.255:3603`) | servidor gRPC | [RACE RESULT KB 33019: SDK de Ubidium](https://www.raceresult.com/en-us/support/kbexport2?id=33019) |
| `ubidium-client` | RACE RESULT Ubidium configurado con un «servidor personalizado»: se conecta a un `TimingServer` (`ubidium-client:FINISH=127.0.0.1:8443`, h2c), envía su id en el metadato `device-id`, mantiene abiertos los *streams* de pasadas, estado y comandos, contesta a `CmdPing` y reconecta cuando se cierra un *stream*. En modo servidor el equipo también contesta al `Ping` unario | cliente gRPC | ídem |
| `impinj-http` | *Stream* HTTP de eventos del Impinj IoT Device Interface (NDJSON `tagInventoryEvent`) | servidor HTTP | [Impinj IoT Device Interface](https://platform.impinj.com/site/docs/reader_api_welcome/) |
| `impinj-mqtt` | Los mismos eventos publicados en un *broker* MQTT (`mqtt://host:puerto/topic`) | cliente MQTT | la misma |
| `llrp` | EPCglobal Low Level Reader Protocol 1.0.1/1.1 (`RO_ACCESS_REPORT`) | servidor TCP (5084) | [Estándar LLRP de GS1](https://www.gs1.org/standards/epc-rfid/llrp) |
| `mylaps-client` | Exportador TCP/IP de MYLAPS Timing & Scoring (`Passing` V2, `Store` V1, reenvío hasta el acuse) | conecta al destino (3097) | MYLAPS *T&S TCP-IP V2 Protocol* (documento del fabricante) |
| `p3` | Protocolo binario P3 de los decodificadores AMB/MYLAPS | servidor TCP (5403) | sin especificación pública; basado en *parsers* de código abierto |
| `chronotrack-client` | ChronoTrack Socket Protocol 1 (CTP01, observaciones `CT01_33`) | conecta al destino (61611) | ChronoTrack *Socket Protocol 1* (documento del fabricante) |
| `ipico` | *Stream* ASCII de los lectores Ipico (líneas `aa…` con LRC) | servidor TCP (10000) | *IPICO Reader Serial Protocol* (documento del fabricante) |
| `timingsense` | Exportación por socket TsV1 de timingsense TSConnector | servidor TCP (2020) | timingsense *Socket Export Guide* (documento del fabricante) |
| `serial-ipico`, `serial-rr`, `serial-csv` | Líneas Ipico, pasadas RACE RESULT o CSV por línea serie: el destino `auto` crea un pseudoterminal (Unix) e imprime su ruta; cualquier otro destino es un dispositivo serie existente | puerto serie | como arriba |
| `file-csv` | CSV incremental (`bib,tag,timestamp,antenna,rssi_dbm`) | fichero | — |
| `file-rr` | Fichero incremental de pasadas RACE RESULT | fichero | — |
| `file-jsonl` | JSON Lines incremental de Impinj | fichero | — |

Los codificadores están en el crate hermano [`wodira-timing-protocols`](../wodira-timing-protocols/README.es.md), que además interpreta todos los formatos.

## Compilar e instalar

Necesita Rust (el workspace fija la versión en `rust-toolchain.toml`; la mínima del crate está en `Cargo.toml`, `rust-version`).

```sh
cargo build --release -p wodira-timing-emulator
# binario: target/release/wodira-timing-emulator
cargo install --path crates/wodira-timing-emulator   # opcional
```

Los ejemplos suponen el binario en el `PATH`; desde el repositorio, cambia `wodira-timing-emulator` por `cargo run -p wodira-timing-emulator --`.

## Inicio rápido

```sh
# Perfiles incluidos
wodira-timing-emulator profiles

# Carrera de 10 km en asfalto, 100 veces más rápida, como decodificador RACE RESULT en el puerto 3601
wodira-timing-emulator run --profile road --speed 100 --output rr-tcp:FINISH=127.0.0.1:3601

# Varias salidas a la vez; consola interactiva por stdin
wodira-timing-emulator run --profile road --speed 100 --interactive \
  --output rr-tcp:FINISH=127.0.0.1:3601 \
  --output impinj-http:KM5=127.0.0.1:8080 \
  --output file-csv:START=./start.csv

# Lista de participantes y recorrido para tu software, y después la carrera
wodira-timing-emulator roster --profile hybrid --out-dir ./setup   # participants.csv + setup.json
wodira-timing-emulator run --profile hybrid --speed 50 --write-setup ./setup \
  --output llrp:*=0.0.0.0:5084

# Parte de un perfil, edítalo y ejecuta tu escenario
wodira-timing-emulator scenario --profile trail > trail.toml
wodira-timing-emulator run --scenario trail.toml --speed 200 --output file-rr:*=./trail.txt

# Ejemplo incluido
wodira-timing-emulator run --scenario crates/wodira-timing-emulator/scenarios/club-5k.toml \
  --speed 50 --output 'file-csv:*=./club-5k.csv'
```

Pon entre comillas los destinos con `*` en *shells* que expanden comodines (`'file-csv:*=./x.csv'`).

### Perfiles

| Perfil | Qué simula |
|---|---|
| `road` | Salida masiva por cajones (dos oleadas), parciales por km, tiempo pistola; 1500 participantes, 10 km |
| `trail` | Avituallamientos, desnivel, abandonos y cortes horarios; 400 participantes, 42 km |
| `cycling` | Vueltas sobre una sola línea, llegadas en pelotón; 120 ciclistas, 10 × 6 km |
| `hybrid` | Formato tipo HYROX: 8 × (1 km + estación), tandas de 20, alfombras de roxzone cruzadas una y otra vez |
| `triathlon` | Natación, T1, bici, T2, carrera; oleadas masculina y femenina |

Ajustes de los perfiles: `--participants`, `--distance-km`, `--laps`, `--start`, `--timezone`, `--chip-format` (`epc`, `transponder`, `bib`, `mylaps`, `ipico`).

## Referencia del escenario TOML

`wodira-timing-emulator scenario --profile <p>` imprime un escenario completo; [`scenarios/club-5k.toml`](scenarios/club-5k.toml) es uno pequeño escrito a mano. Las claves no se traducen.

| Clave | Significado |
|---|---|
| `name` | Nombre de la carrera |
| `discipline` | `road`, `trail`, `cycling`, `hybrid`, `triathlon` (fija ritmos base y el modo de tiempo pistola/chip) |
| `timezone` | Zona IANA de los relojes de los equipos (p. ej. `Europe/Madrid`) |
| `start` | Hora local de salida de la primera oleada, `YYYY-MM-DDTHH:MM:SS` (opcional; por omisión, ahora) |
| `participants` | Número de inscritos |
| `seed` | Semilla aleatoria (por omisión 42) |
| `chip_format` | `epc`, `transponder`, `bib`, `mylaps`, `ipico` |
| `min_lap_secs` | Segundos mínimos entre dos vueltas sobre la misma alfombra (va a `setup.json`; por omisión 10) |
| `[[timing_points]]` | `id`, `name`, `antennas` (por omisión 2) |
| `[[splits]]` | Recorrido ordenado: `id`, `name`, `timing_point`, `kind` (`start` el primero, `finish` el último, `split` en medio), `lap` (por omisión 1), `distance_m`, `cutoff_secs` (retirado si llega más tarde que esto desde su salida), `leg` |
| `leg` | Esfuerzo hasta el parcial: `kind` (`run`, `bike`, `swim`, `station`, `transition`), `distance_m`, `nominal_secs` (estaciones y transiciones), `elevation_gain_m`, `label` |
| `[[categories]]` | `id`, `gender`, `share` (peso en el pelotón), `pace_factor` (1,0 medio, < 1 más rápido), `team_size` (2 para parejas con un solo chip) |
| `[[waves]]` | `id`, `offset_secs` (desfase del disparo), `crossing_spread_secs` (tiempo que tarda la oleada en cruzar la salida), `categories` (vacío = cualquiera), `capacity` (tamaño de tanda) |
| `[behaviour]` | `bounce_rate`, `dns_rate`, `dnf_rate`, `miss_rate`, `ghost_rate`, `ability_sd`, `bunch_gap_secs` (rueda en ciclismo) |

`--participants`, `--start`, `--seed` y `--timezone` en la línea de comandos sustituyen a los del fichero; si no se indican, se respetan la semilla y la zona del fichero. `run` acepta además `--bounce-rate`, `--ghost-rate` y `--dnf-rate`.

`roster` y `run --write-setup` escriben dos ficheros neutros: `participants.csv` (`bib,chips,name,category,gender,wave`) y `setup.json` (puntos, parciales en orden, hora de disparo de cada oleada y modo de tiempo).

## Fallos

| Opción / comando de consola | Fallo |
|---|---|
| oleadas con `crossing_spread_secs`, `burst <n> <punto>` | Ráfagas de salida masiva |
| `bounce_rate`, `--bounce-rate` | Lecturas repetidas del mismo chip en pocos segundos |
| `ghost_rate`, `ghost <punto>` | Chips no inscritos |
| `--disconnect-every N --disconnect-for S`, `disconnect <punto\|*> [seg]` | Cierre brusco del socket; se rechazan conexiones durante un tiempo |
| `--latency-ms` | Latencia añadida a cada escritura de red |
| `--malformed-rate`, `malformed <punto\|*>` | Registros corruptos |
| `--drift PUNTO=ms` | Deriva del reloj de un punto (`*` para todos) |
| `--rr-no-gps` | Fechas RACE RESULT `0000-00-0N` (sin GPS) |
| `--rr-test-mode` | El decodificador arranca en modo test hasta `STARTOPERATION` |
| `--impinj-manual-start` | El lector espera a que se arranque el preset |
| `--split-file-writes` | Las líneas de fichero se escriben en dos veces (líneas parciales) |

### Consola interactiva y comandos programados

Con `--interactive` el emulador lee comandos por stdin (las palabras de los comandos no se traducen):

```text
pause | resume | speed <x> | step <seg> | fire <dorsal|chip> <punto> | burst <n> <punto> | ghost <punto> |
disconnect <punto|*> [seg] | malformed <punto|*> | status | quit
```

Los mismos comandos se pueden programar desde la línea de comandos en un momento de la carrera (segundos desde el primer disparo) con `--at SEGUNDOS=COMANDO`, repetible:

```sh
wodira-timing-emulator run --profile road --speed 50 --output rr-tcp:*=127.0.0.1:3601 \
  --at '0=burst 200 START' --at '900=disconnect FINISH 20' --at '1200=fire 1042 FINISH' --at '1500=ghost FINISH'
```

Los comandos programados solo se ejecutan mientras la simulación sigue activa: como por omisión termina tras la última lectura, los posteriores necesitan `--keep-alive`.

## *Replay*

Reemite un fichero grabado respetando los intervalos entre lecturas, por cualquier salida:

```sh
wodira-timing-emulator replay --input ./finish.txt --format rr --timing-point FINISH \
  --output rr-tcp:FINISH=127.0.0.1:3601
```

Formatos: `csv` (`bib,tag,timestamp,antenna,rssi_dbm`), `rr` (pasadas RACE RESULT con o sin `#P;`, normalmente `.txt`) y `jsonl` (eventos Impinj). Las marcas de tiempo se desplazan para que la primera lectura ocurra ahora (`--keep-timestamps` las conserva); `--race-date` resuelve las fechas RACE RESULT sin GPS. Las líneas que no se entienden se saltan y se cuentan.

## Determinismo

La carrera (participantes, chips, niveles, cada paso, rebotes y fantasmas) depende solo del escenario y su semilla: el mismo escenario con la misma `--seed` produce exactamente las mismas lecturas en cualquier máquina. Lo único que depende del reloj real es la hora de salida si no se indica `--start` y el momento en que se procesan los comandos interactivos o programados. Los fallos usan su propia secuencia aleatoria con semilla.

## Idioma

La interfaz (ayuda, mensajes, errores y consola) está en inglés y en español. Orden de elección: `--lang en|es`, después la variable de entorno `WODIRA_EMU_LANG`, después el idioma del sistema (`LC_ALL`, `LC_MESSAGES`, `LANG`; español si empieza por `es`) y, si no, inglés. La salida de los protocolos, los formatos de fichero, las claves TOML, los nombres de las opciones y las palabras de los comandos de consola nunca se traducen. Se aceptan contribuciones con más idiomas (`src/i18n.rs`).

## Limitaciones

- Los *datos* de los perfiles incluidos (nombres como «Meta», identificadores de categoría) están en español: son contenido del escenario, no textos de la interfaz. Escribe tu propio escenario para otros nombres.
- Las líneas de diagnóstico (conexiones, errores de una salida) son *logs* de `tracing` en inglés; `RUST_LOG=warn` las silencia.
- Ubidium se sirve sin TLS (h2c); los equipos reales usan TLS en el puerto 443. Su `Shout` pone `h2c://host:puerto` en `address` para que quien escucha sepa dónde conectar; un equipo real envía su IP y sirve TLS en el 443. Verificado contra las clases del propio SDK de RACE RESULT con [`tools/ubidium-sdk-interop`](../../tools/ubidium-sdk-interop/README.md).
- Las salidas serie por pseudoterminal necesitan un sistema tipo Unix.
- AMB P3 no tiene especificación pública: su CRC y algunos tamaños de campo son suposiciones (ver `wodira-timing-protocols`).
- Las lecturas salen de un modelo estadístico: son verosímiles, no la copia de una carrera real.

## Marcas y afiliación

RACE RESULT, Ubidium, Impinj, MYLAPS, AMB, ChronoTrack, Ipico, timingsense, Copérnico, HYROX y otros nombres son marcas de sus respectivos propietarios. Este proyecto no está afiliado a ninguno de ellos ni cuenta con su respaldo o patrocinio. Las implementaciones de los protocolos se basan en documentación pública y, cuando no existe, en implementaciones interoperables de código abierto; se ofrecen para pruebas e interoperabilidad.

## Licencia

Con licencia, a tu elección, de

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) o <https://www.apache.org/licenses/LICENSE-2.0>)
- licencia MIT ([LICENSE-MIT](LICENSE-MIT) o <https://opensource.org/licenses/MIT>)

Salvo que indiques lo contrario, cualquier contribución que envíes intencionadamente para incluirla en este crate, tal como la define la licencia Apache-2.0, tendrá la doble licencia anterior, sin términos ni condiciones adicionales.

Ver también [CHANGELOG.md](CHANGELOG.md) y [CONTRIBUTING.md](CONTRIBUTING.md).
