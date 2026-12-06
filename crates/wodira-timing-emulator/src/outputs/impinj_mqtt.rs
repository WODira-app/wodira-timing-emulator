//! Impinj IoT Device Interface MQTT publishing (RF-EMU-06): one JSON event
//! per message on the configured `eventTopic`, like `PUT /api/v1/mqtt`
//! (`brokerHostname`, `brokerPort`, `clientId`, `eventTopic`,
//! `eventQualityOfService`).

use std::time::Duration;

use rumqttc::{AsyncClient, MqttOptions, QoS};
use tokio::sync::mpsc;

use super::{DeviceProfile, Fault, OutputEvent, malformed_json, to_impinj};

#[derive(Clone)]
pub struct MqttConfig {
    pub broker_host: String,
    pub broker_port: u16,
    /// `^[a-zA-Z0-9]+$`, max 23 chars on the reader.
    pub client_id: String,
    pub event_topic: String,
    pub qos: u8,
    pub device: DeviceProfile,
}

/// Parses `mqtt://host[:port]/topic/path`.
pub fn parse_target(target: &str) -> anyhow::Result<(String, u16, String)> {
    let rest = target.strip_prefix("mqtt://").unwrap_or(target);
    let (hostport, topic) =
        rest.split_once('/').ok_or_else(|| anyhow::anyhow!("MQTT target needs a topic: {target}"))?;
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse()?),
        None => (hostport.to_string(), 1883),
    };
    if topic.contains('#') || topic.contains('+') {
        anyhow::bail!("eventTopic must not contain wildcards");
    }
    Ok((host, port, topic.to_string()))
}

pub async fn run(config: MqttConfig, mut rx: mpsc::Receiver<OutputEvent>) -> anyhow::Result<()> {
    let mut options = MqttOptions::new(&config.client_id, &config.broker_host, config.broker_port);
    options.set_keep_alive(Duration::from_secs(30));
    let (client, mut eventloop) = AsyncClient::new(options, 10_000);
    tokio::spawn(async move {
        loop {
            if let Err(e) = eventloop.poll().await {
                tracing::warn!(error = %e, "MQTT connection error; retrying");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    });
    let qos = match config.qos {
        0 => QoS::AtMostOnce,
        2 => QoS::ExactlyOnce,
        _ => QoS::AtLeastOnce,
    };
    tracing::info!(broker = %config.broker_host, topic = %config.event_topic, "Impinj MQTT publisher ready");
    while let Some(event) = rx.recv().await {
        let payload = match event {
            OutputEvent::Read(read) => serde_json::to_string(&to_impinj(&read, &config.device))?,
            OutputEvent::Fault(Fault::Malformed) => malformed_json(),
            OutputEvent::Fault(Fault::Disconnect { for_ms }) => {
                // Reader loses its uplink: it buffers events and flushes later.
                let _ = client.disconnect().await;
                tokio::time::sleep(Duration::from_millis(for_ms)).await;
                continue;
            }
        };
        client.publish(&config.event_topic, qos, false, payload).await?;
    }
    Ok(())
}
