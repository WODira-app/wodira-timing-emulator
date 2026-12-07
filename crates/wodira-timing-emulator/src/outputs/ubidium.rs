//! RACE RESULT Ubidium emulation: the `raceresult.ubidium.TimingSystem`
//! gRPC service with its `OpenPassingStream` and `OpenStatusStream` methods
//! and the `Ping` keep-alive, and optionally the UDP availability broadcast
//! (`Shout`), over plain HTTP/2 (h2c; a real Ubidium serves TLS on 443 with
//! certificates from the RACE RESULT CA).
//!
//! With [`run_client`] the device connects out instead, like a Ubidium
//! configured with a "custom server": it calls the `TimingServer` there,
//! holds its passing, status and command streams open (sending its `device-id`
//! in the request metadata), answers `CmdPing` with `CmdPong` and reconnects
//! whenever a stream ends.
//!
//! Passings are stored with increasing ids starting at 1. A `Get` command
//! replays stored passings from the requested start (`id` inclusive, a
//! passing number, or a start reference) and then, until stopped, streams
//! new passings live, or stops after `count` passings or at the newest one
//! (`CURRENTLY_EXISTING`, `END_OF_FILE`: there is a single file). `Ack`
//! commands are accepted and ignored.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::http::uri::PathAndQuery;
use tonic::codegen::{BoxFuture, Service, http};
use tonic::server::{Grpc, NamedService, StreamingService, UnaryService};
use tonic::{Request, Response, Status, Streaming};
use wodira_timing_protocols::ubidium::{
    BatteryState, CmdGetPassings, CmdPing, CmdPong, CommandRequest, CommandResponse, DEVICE_ID_METADATA, EndReference,
    Location, PASSING_STREAM_PATH, PING_PATH, Passing, PassingRequest, PassingResponse, PowerSource,
    SERVER_COMMAND_STREAM_PATH, SERVER_PASSING_STREAM_PATH, SERVER_STATUS_STREAM_PATH, STATUS_STREAM_PATH, Shout,
    StartReference, Status as DeviceStatus, StatusRequest, StatusResponse, Time, Welcome, cmd_get_passings,
    command_request, command_response, passing_request, passing_response, status, status_request, status_response,
};

use super::{DeviceProfile, Fault, OutputEvent, to_ubidium};

#[derive(Debug, Clone)]
pub struct UbidiumConfig {
    pub listen: String,
    /// Device id, e.g. `u-40153` (also the TLS name of a real device).
    pub device_id: String,
    pub device: DeviceProfile,
    /// UDP destination of the availability broadcast (`Shout`), e.g.
    /// `255.255.255.255:3603`; none: silent.
    pub shout: Option<String>,
}

impl UbidiumConfig {
    /// Output target: `0.0.0.0:50051`, optionally `?shout=255.255.255.255:3603`.
    pub fn from_target(target: &str, device_id: String, device: DeviceProfile) -> Self {
        let (listen, shout) = match target.split_once("?shout=") {
            Some((listen, shout)) => (listen.to_string(), Some(shout.to_string())),
            None => (target.to_string(), None),
        };
        Self { listen, device_id, device, shout }
    }
}

#[derive(Default)]
struct Store {
    passings: Vec<Passing>,
}

#[derive(Clone)]
struct TimingSystem {
    store: Arc<Mutex<Store>>,
    live: broadcast::Sender<Option<Passing>>,
    device: Arc<DeviceInfo>,
}

/// What the emulated device reports on its status stream and shouts.
struct DeviceInfo {
    id: String,
    name: String,
    gps: bool,
    started: std::time::Instant,
}

fn battery(level: u32) -> status::BatterySlot {
    status::BatterySlot {
        data: Some(status::battery_slot::Data::Battery(status::BatteryData {
            level: Some(level),
            remaining: None,
            state: Some(BatteryState::Discharging as i32),
        })),
    }
}

impl TimingSystem {
    fn status(&self) -> DeviceStatus {
        let minutes = self.device.started.elapsed().as_secs() / 60;
        DeviceStatus {
            time: Some(Time::from_utc(chrono::Utc::now(), 0)),
            id: Some(self.device.id.clone()),
            name: Some(self.device.name.clone()),
            version: Some(concat!("wodira-emulator-", env!("CARGO_PKG_VERSION")).into()),
            cust_no: Some(0),
            passing_id: Some(self.store.lock().unwrap().passings.last().map_or(0, |p| p.id)),
            gps: Some(status::Gps {
                data: Some(if self.device.gps {
                    status::gps::Data::Location(Location { lat: 40.4168, long: -3.7038, alt: 657.0 })
                } else {
                    status::gps::Data::NoFix(true)
                }),
            }),
            // One battery losing 1 % every 3 minutes from 96 %.
            battery_slot1: Some(battery(96u64.saturating_sub(minutes / 3).max(5) as u32)),
            battery_slot2: Some(status::BatterySlot { data: Some(status::battery_slot::Data::Empty(true)) }),
            temperature: Some(27.5),
            power: Some(status::Power { source: Some(PowerSource::None as i32) }),
        }
    }

    async fn serve_status(
        self,
        mut requests: Streaming<StatusRequest>,
        out: mpsc::Sender<Result<StatusResponse, Status>>,
    ) {
        let wrap = |s: DeviceStatus| Ok(StatusResponse { response: Some(status_response::Response::Status(s)) });
        let mut every: Option<std::time::Duration> = None;
        let mut last = self.status();
        loop {
            let tick = async {
                match every {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                request = requests.message() => {
                    let Ok(Some(request)) = request else { return };
                    match request.cmd {
                        Some(status_request::Cmd::Get(get)) => {
                            last = self.status();
                            if out.send(wrap(last.clone())).await.is_err() {
                                return;
                            }
                            every = get.continues.then(|| {
                                let secs = get.push_time.map_or(10, |d| d.seconds).clamp(1, 3600);
                                std::time::Duration::from_secs(secs as u64)
                            });
                        }
                        Some(status_request::Cmd::Stop(_)) => every = None,
                        None => {}
                    }
                }
                _ = tick => {
                    // Updates carry only what changed, like the device.
                    let now = self.status();
                    let mut update = DeviceStatus { time: now.time.clone(), ..Default::default() };
                    if now.passing_id != last.passing_id {
                        update.passing_id = now.passing_id;
                    }
                    if now.battery_slot1 != last.battery_slot1 {
                        update.battery_slot1 = now.battery_slot1.clone();
                    }
                    last = now;
                    if out.send(wrap(update)).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// `OpenStatusStream` handler (same device, other method).
#[derive(Clone)]
struct StatusStream(TimingSystem);

impl StreamingService<StatusRequest> for StatusStream {
    type Response = StatusResponse;
    type ResponseStream = ReceiverStream<Result<StatusResponse, Status>>;
    type Future = BoxFuture<Response<Self::ResponseStream>, Status>;

    fn call(&mut self, request: Request<Streaming<StatusRequest>>) -> Self::Future {
        let this = self.0.clone();
        Box::pin(async move {
            let (tx, rx) = mpsc::channel(64);
            tokio::spawn(this.serve_status(request.into_inner(), tx));
            Ok(Response::new(ReceiverStream::new(rx)))
        })
    }
}

impl NamedService for TimingSystem {
    const NAME: &'static str = "raceresult.ubidium.TimingSystem";
}

type ResponseStream = ReceiverStream<Result<PassingResponse, Status>>;

fn response(r: passing_response::Response) -> Result<PassingResponse, Status> {
    Ok(PassingResponse { response: Some(r) })
}

impl TimingSystem {
    /// Ids to replay for a `Get`, inclusive.
    fn first_id(&self, get: &CmdGetPassings) -> u64 {
        let store = self.store.lock().unwrap();
        let current = store.passings.last().map_or(0, |p| p.id);
        match &get.start {
            Some(cmd_get_passings::Start::Id(id)) => *id,
            Some(cmd_get_passings::Start::No(no)) => store
                .passings
                .iter()
                .find(|p| p.no.is_some_and(|n| (n.file, n.no) >= (no.file, no.no)))
                .map_or(current + 1, |p| p.id),
            Some(cmd_get_passings::Start::StartRef(r)) => match StartReference::try_from(*r) {
                Ok(StartReference::Now) => current + 1,
                _ => 1,
            },
            None => current + 1,
        }
    }

    async fn serve_stream(
        self,
        mut requests: Streaming<PassingRequest>,
        out: mpsc::Sender<Result<PassingResponse, Status>>,
    ) {
        let current_id = self.store.lock().unwrap().passings.last().map_or(0, |p| p.id);
        if out
            .send(response(passing_response::Response::Welcome(Welcome { current_id, current_no: None, cust_no: 0 })))
            .await
            .is_err()
        {
            return;
        }
        let mut live = self.live.subscribe();
        let mut streaming_from: Option<u64> = None;
        // `count` end: passings still to send in this request.
        let mut budget: Option<u32> = None;
        loop {
            tokio::select! {
                request = requests.message() => {
                    let Ok(Some(request)) = request else { return };
                    match request.cmd {
                        Some(passing_request::Cmd::Get(get)) => {
                            // Subscribe before the snapshot so nothing falls in between.
                            live = self.live.subscribe();
                            let from = self.first_id(&get);
                            budget = match get.end {
                                Some(cmd_get_passings::End::Count(n)) => Some(n),
                                _ => None,
                            };
                            // Only what exists now (single file: end of file too).
                            let until_stopped = !matches!(
                                get.end.as_ref().map(|e| match e {
                                    cmd_get_passings::End::EndRef(r) => EndReference::try_from(*r).ok(),
                                    cmd_get_passings::End::Count(_) => None,
                                }),
                                Some(Some(EndReference::CurrentlyExisting | EndReference::EndOfFile))
                            );
                            let replay: Vec<Passing> =
                                self.store.lock().unwrap().passings.iter().filter(|p| p.id >= from).cloned().collect();
                            let mut last = from.saturating_sub(1);
                            for p in replay {
                                if budget == Some(0) {
                                    break;
                                }
                                budget = budget.map(|b| b - 1);
                                last = p.id;
                                if out.send(response(passing_response::Response::Passing(p))).await.is_err() {
                                    return;
                                }
                            }
                            streaming_from = (until_stopped && budget != Some(0)).then_some(last + 1);
                        }
                        Some(passing_request::Cmd::Stop(_)) => streaming_from = None,
                        Some(passing_request::Cmd::Ack(_)) | None => {}
                    }
                }
                passing = live.recv() => match passing {
                    Ok(Some(p)) => {
                        if let Some(next) = streaming_from.filter(|next| p.id >= *next) {
                            budget = budget.map(|b| b.saturating_sub(1));
                            streaming_from = (budget != Some(0)).then_some(next.max(p.id + 1));
                            if out.send(response(passing_response::Response::Passing(p))).await.is_err() {
                                return;
                            }
                        }
                    }
                    // Disconnect fault: drop every open stream.
                    Ok(None) => {
                        let _ = out.send(Err(Status::unavailable("device offline"))).await;
                        return;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = out.send(Err(Status::resource_exhausted("client too slow"))).await;
                        return;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }
}

impl StreamingService<PassingRequest> for TimingSystem {
    type Response = PassingResponse;
    type ResponseStream = ResponseStream;
    type Future = BoxFuture<Response<ResponseStream>, Status>;

    fn call(&mut self, request: Request<Streaming<PassingRequest>>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
            let (tx, rx) = mpsc::channel(1024);
            tokio::spawn(this.serve_stream(request.into_inner(), tx));
            Ok(Response::new(ReceiverStream::new(rx)))
        })
    }
}

impl<B> Service<http::Request<B>> for TimingSystem
where
    B: tonic::codegen::Body + Send + 'static,
    B::Error: Into<tonic::codegen::StdError> + Send + 'static,
{
    type Response = http::Response<tonic::body::Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _cx: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<B>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
            match request.uri().path() {
                PASSING_STREAM_PATH => {
                    let codec = tonic_prost::ProstCodec::<PassingResponse, PassingRequest>::default();
                    Ok(Grpc::new(codec).streaming(this, request).await)
                }
                STATUS_STREAM_PATH => {
                    let codec = tonic_prost::ProstCodec::<StatusResponse, StatusRequest>::default();
                    Ok(Grpc::new(codec).streaming(StatusStream(this), request).await)
                }
                PING_PATH => {
                    let codec = tonic_prost::ProstCodec::<CmdPong, CmdPing>::default();
                    Ok(Grpc::new(codec).unary(PingHandler, request).await)
                }
                _ => {
                    Ok(Status::unimplemented("only OpenPassingStream, OpenStatusStream and Ping are emulated")
                        .into_http())
                }
            }
        })
    }
}

/// `Ping` handler: answers every ping.
#[derive(Clone)]
struct PingHandler;

impl UnaryService<CmdPing> for PingHandler {
    type Response = CmdPong;
    type Future = BoxFuture<Response<CmdPong>, Status>;

    fn call(&mut self, _: Request<CmdPing>) -> Self::Future {
        Box::pin(async { Ok(Response::new(CmdPong {})) })
    }
}

fn device_service(config: &UbidiumConfig) -> TimingSystem {
    let (live, _) = broadcast::channel(65_536);
    let device = Arc::new(DeviceInfo {
        id: config.device_id.clone(),
        name: config.device.box_name.clone(),
        gps: config.device.gps,
        started: std::time::Instant::now(),
    });
    TimingSystem { store: Arc::new(Mutex::new(Store::default())), live, device }
}

pub async fn run(config: UbidiumConfig, rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let addr: SocketAddr = tokio::net::lookup_host(&config.listen)
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("cannot resolve {}", config.listen))?;
    let service = device_service(&config);
    let server = service.clone();
    tokio::spawn(async move {
        if let Err(e) = tonic::transport::Server::builder().serve(addr, server).await {
            tracing::error!(error = %e, "Ubidium gRPC server stopped");
        }
    });
    tracing::info!(%addr, device = %config.device_id, "Ubidium gRPC listening (h2c)");
    if let Some(dest) = config.shout.clone() {
        tokio::spawn(shout(service.clone(), addr, dest));
    }
    record(service, &config, rx).await
}

/// The device as a client of a `TimingServer` at `config.listen`
/// (`host:port`, h2c).
pub async fn run_client(config: UbidiumConfig, rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let service = device_service(&config);
    let server = config.listen.clone();
    let device = service.clone();
    tokio::spawn(async move {
        loop {
            match push_session(&device, &server).await {
                Ok(()) => tracing::info!(%server, "TimingServer closed the streams; reconnecting"),
                Err(e) => tracing::warn!(%server, error = %e, "TimingServer not reachable; retrying"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
    tracing::info!(server = %config.listen, device = %config.device_id, "Ubidium connecting out to a TimingServer (h2c)");
    record(service, &config, rx).await
}

/// A stream request carrying the device id, as a Ubidium sends it.
fn with_device<T>(stream: T, device_id: &tonic::metadata::AsciiMetadataValue) -> Request<T> {
    let mut r = Request::new(stream);
    r.metadata_mut().insert(DEVICE_ID_METADATA, device_id.clone());
    r
}

/// One connection to the `TimingServer`: the three streams until the
/// passing stream ends (server gone or a disconnect fault).
async fn push_session(service: &TimingSystem, server: &str) -> anyhow::Result<()> {
    use tokio_stream::StreamExt as _;
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{server}"))?
        .connect_timeout(std::time::Duration::from_secs(5))
        .connect()
        .await?;
    let mut grpc = tonic::client::Grpc::new(channel);
    let device_id: tonic::metadata::AsciiMetadataValue = service.device.id.parse()?;

    // Status stream: the server asks, the device answers as on its own port.
    grpc.ready().await?;
    let (status_tx, status_rx) = mpsc::channel::<Result<StatusResponse, Status>>(64);
    let status_in = grpc
        .streaming(
            with_device(ReceiverStream::new(status_rx).map_while(Result::ok), &device_id),
            PathAndQuery::from_static(SERVER_STATUS_STREAM_PATH),
            tonic_prost::ProstCodec::<StatusResponse, StatusRequest>::default(),
        )
        .await?
        .into_inner();
    let status_task = tokio::spawn(service.clone().serve_status(status_in, status_tx));

    // Command stream: only pings are answered.
    grpc.ready().await?;
    let (command_tx, command_rx) = mpsc::channel::<CommandResponse>(16);
    let mut commands = grpc
        .streaming(
            with_device(ReceiverStream::new(command_rx), &device_id),
            PathAndQuery::from_static(SERVER_COMMAND_STREAM_PATH),
            tonic_prost::ProstCodec::<CommandResponse, CommandRequest>::default(),
        )
        .await?
        .into_inner();
    let command_task = tokio::spawn(async move {
        while let Ok(Some(command)) = commands.message().await {
            let response = match command.cmd {
                Some(command_request::Cmd::Ping(_)) => command_response::Response::Pong(CmdPong {}),
                None => command_response::Response::Error(wodira_timing_protocols::ubidium::Error {
                    code: 12,
                    message: "command not emulated".into(),
                }),
            };
            if command_tx.send(CommandResponse { request_id: command.id, response: Some(response) }).await.is_err() {
                return;
            }
        }
    });

    grpc.ready().await?;
    let (passing_tx, passing_rx) = mpsc::channel::<Result<PassingResponse, Status>>(1024);
    let passings_in = grpc
        .streaming(
            with_device(ReceiverStream::new(passing_rx).map_while(Result::ok), &device_id),
            PathAndQuery::from_static(SERVER_PASSING_STREAM_PATH),
            tonic_prost::ProstCodec::<PassingResponse, PassingRequest>::default(),
        )
        .await?
        .into_inner();
    service.clone().serve_stream(passings_in, passing_tx).await;
    status_task.abort();
    command_task.abort();
    Ok(())
}

/// Stores every emitted read as a passing and hands it to the live streams.
async fn record(
    service: TimingSystem,
    config: &UbidiumConfig,
    mut rx: mpsc::Receiver<OutputEvent>,
) -> anyhow::Result<()> {
    while let Some(event) = rx.recv().await {
        match event {
            OutputEvent::Read(read) => {
                let passing = {
                    let mut store = service.store.lock().unwrap();
                    let id = store.passings.len() as u64 + 1;
                    let passing = to_ubidium(&read, id, &config.device_id, &config.device);
                    store.passings.push(passing.clone());
                    passing
                };
                let _ = service.live.send(Some(passing));
            }
            OutputEvent::Fault(Fault::Disconnect { .. }) => {
                let _ = service.live.send(None);
            }
            // gRPC frames are length-prefixed protobuf: there is no
            // "half-corrupt line" a device would send.
            OutputEvent::Fault(Fault::Malformed) => {}
        }
    }
    Ok(())
}

/// Announces the device like a Ubidium does (UDP `Shout`, every 2 s). The
/// address carries `h2c://host:port` so a listener knows this server is
/// plaintext on a non-standard port.
async fn shout(service: TimingSystem, listen: SocketAddr, dest: String) {
    use tonic_prost::prost::Message as _;
    let socket = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "Ubidium shout socket");
            return;
        }
    };
    let _ = socket.set_broadcast(true);
    let mut every = tokio::time::interval(std::time::Duration::from_secs(2));
    loop {
        every.tick().await;
        let shout = Shout { status: Some(service.status()), address: format!("h2c://{listen}") };
        if let Err(e) = socket.send_to(&shout.encode_to_vec(), &dest).await {
            tracing::warn!(error = %e, %dest, "Ubidium shout not sent");
        }
    }
}
