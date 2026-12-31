//! MQTT 3.1.1 and 5 over TCP or TLS.

use std::collections::VecDeque;
use std::time::Duration;

use rumqttc::v5::mqttbytes as five;
use rumqttc::{v5, Transport};
use tokio::sync::mpsc::UnboundedReceiver;

use super::{LiveCmd, LiveState, Log, Socket, Way};

/// Host, port and TLS of a broker address.
fn broker(url: &str) -> Result<(String, u16, bool), String> {
    let u = url.trim();
    let (tls, rest) = match u.split_once("://") {
        Some(("mqtt" | "tcp", r)) => (false, r),
        Some(("mqtts" | "ssl" | "tls", r)) => (true, r),
        Some((other, _)) => return Err(format!("{other}:// is not supported for MQTT. Use mqtt:// or mqtts://")),
        None => (false, u),
    };
    let rest = rest.split(['/', '?']).next().unwrap_or_default();
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| format!("“{p}” is not a port"))?),
        None => (rest, if tls { 8883 } else { 1883 }),
    };
    if host.is_empty() {
        return Err("Enter the address of the broker, such as mqtt://localhost:1883".into());
    }
    Ok((host.to_string(), port, tls))
}

/// The two versions of the library have the same shape under different names.
macro_rules! session {
    ($log:expr, $s:expr, $rx:expr, $options:expr, $client:ty, $event:path, $packet:ident :: $kind:ident, $qos:ident :: $qos_kind:ident, $topic:expr, $refused:expr) => {{
        use $packet::$kind as P;
        use $qos::$qos_kind as Q;
        let level = |n: u8| match n {
            0 => Q::AtMostOnce,
            1 => Q::AtLeastOnce,
            _ => Q::ExactlyOnce,
        };
        let (client, mut events) = <$client>::new($options, 64);
        // Topics whose answer has not come yet.
        let mut waiting: VecDeque<(String, u8)> = VecDeque::new();
        let mut leaving: VecDeque<String> = VecDeque::new();
        for t in $s.settings.mqtt_topics.iter().filter(|t| t.on && !t.name.trim().is_empty()) {
            waiting.push_back((t.name.trim().to_string(), t.qos));
        }
        let first: Vec<_> = waiting.iter().cloned().collect();
        let mut tried = 0;
        loop {
            tokio::select! {
                e = events.poll() => match e {
                    Ok($event(P::ConnAck(a))) => {
                        tried = 0;
                        $log.state(LiveState::Open);
                        $log.push(Way::Info, "", "Connected", vec![("session present".into(), a.session_present.to_string())]);
                        for (t, q) in &first {
                            client.subscribe(t.clone(), level(*q)).await.map_err(|e| e.to_string())?;
                        }
                    }
                    Ok($event(P::Publish(p))) => {
                        let topic: String = $topic(&p.topic);
                        let more = vec![("QoS".to_string(), (p.qos as u8).to_string()), ("retained".to_string(), p.retain.to_string())];
                        match std::str::from_utf8(&p.payload) {
                            Ok(t) => $log.push(Way::In, &topic, t, more),
                            Err(_) => $log.binary(Way::In, &topic, &p.payload, more),
                        }
                    }
                    Ok($event(P::SubAck(a))) => for code in &a.return_codes {
                        let Some((topic, qos)) = waiting.pop_front() else { break };
                        if format!("{code:?}").starts_with("Success") {
                            $log.push(Way::Info, &topic, format!("Subscribed with QoS {qos}"), Vec::new());
                            $log.change(|v| {
                                v.topics.retain(|t| t.0 != topic);
                                v.topics.push((topic, qos));
                            });
                        } else {
                            $log.push(Way::Fault, &topic, format!("The broker refused the subscription: {code:?}"), Vec::new());
                        }
                    },
                    Ok($event(P::UnsubAck(_))) => if let Some(topic) = leaving.pop_front() {
                        $log.push(Way::Info, &topic, "Unsubscribed", Vec::new());
                        $log.change(|v| v.topics.retain(|t| t.0 != topic));
                    },
                    Ok($event(P::PubAck(a))) => $log.push(Way::Info, "delivered", format!("Message {} reached the broker", a.pkid), Vec::new()),
                    Ok($event(P::PubComp(a))) => $log.push(Way::Info, "delivered", format!("Message {} was delivered exactly once", a.pkid), Vec::new()),
                    Ok($event(other)) if format!("{other:?}").starts_with("Disconnect") => return Err(format!("The broker ended the connection: {other:?}")),
                    Ok(_) => {}
                    Err(e) => {
                        let why = $refused(&e);
                        if tried >= $s.settings.reconnect_attempts {
                            return Err(why);
                        }
                        tried += 1;
                        $log.state(LiveState::Connecting);
                        $log.info(format!("{why}. Try {tried} of {} in {} ms", $s.settings.reconnect_attempts, $s.settings.reconnect_ms));
                        waiting = first.iter().cloned().collect();
                        tokio::time::sleep(Duration::from_millis($s.settings.reconnect_ms)).await;
                    }
                },
                cmd = $rx.recv() => {
                    let done = match cmd {
                        Some(LiveCmd::Publish { topic, payload, qos, retain }) => {
                            let more = vec![("QoS".to_string(), qos.to_string()), ("retained".to_string(), retain.to_string())];
                            match std::str::from_utf8(&payload) {
                                Ok(t) => $log.push(Way::Out, &topic, t, more),
                                Err(_) => $log.binary(Way::Out, &topic, &payload, more),
                            }
                            client.publish(topic, level(qos), retain, payload).await
                        }
                        Some(LiveCmd::Subscribe { topic, qos }) => {
                            waiting.push_back((topic.clone(), qos));
                            client.subscribe(topic, level(qos)).await
                        }
                        Some(LiveCmd::Unsubscribe(topic)) => {
                            leaving.push_back(topic.clone());
                            client.unsubscribe(topic).await
                        }
                        Some(LiveCmd::Close) | None => {
                            let _ = client.disconnect().await;
                            // Lets the goodbye leave.
                            let _ = tokio::time::timeout(Duration::from_millis(300), async { while events.poll().await.is_ok() {} }).await;
                            $log.info("Disconnected");
                            return Ok(());
                        }
                        _ => Ok(()),
                    };
                    done.map_err(|e| e.to_string())?;
                }
            }
        }
    }};
}

pub(super) async fn run(log: &Log, s: Socket, client_id: &str, login: Option<(String, String)>, mut rx: UnboundedReceiver<LiveCmd>) -> Result<(), String> {
    let (host, port, tls) = broker(&s.url)?;
    let id = if client_id.trim().is_empty() { format!("putman-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]) } else { client_id.trim().to_string() };
    log.info(format!("Connecting to {host}:{port} as {id}"));
    let transport = if tls {
        if s.skip_verify {
            return Err("MQTT over TLS always checks the certificate. Turn certificate verification on for this request".into());
        }
        Transport::tls_with_default_config()
    } else {
        Transport::Tcp
    };
    // The library wants 1 second at least for version 3 and 5 for some brokers.
    let alive = Duration::from_secs(u64::from(s.settings.mqtt_keep_alive.max(5)));
    let limit = s.settings.max_message_mb.max(1) as usize * 1024 * 1024;
    let will = s.settings.mqtt_will_topic.trim().to_string();
    let explain = |text: String| text.replace("Mqtt state: ", "").replace("I/O: ", &format!("Could not reach {host}:{port}: "));
    if s.settings.mqtt_version == "5" {
        let mut o = v5::MqttOptions::new(id, host.clone(), port);
        o.set_keep_alive(alive).set_clean_start(s.settings.mqtt_clean).set_transport(transport).set_max_packet_size(Some(limit as u32));
        if s.settings.mqtt_expiry > 0 {
            let mut p = o.connect_properties().unwrap_or_else(five::v5::ConnectProperties::new);
            p.session_expiry_interval = Some(s.settings.mqtt_expiry);
            o.set_connect_properties(p);
        }
        if let Some((user, password)) = login {
            o.set_credentials(user, password);
        }
        if !will.is_empty() {
            let qos = five::qos(s.settings.mqtt_will_qos).unwrap_or(five::QoS::AtMostOnce);
            o.set_last_will(five::v5::LastWill::new(will, s.settings.mqtt_will_message.clone(), qos, s.settings.mqtt_will_retain, None));
        }
        session!(
            log,
            s,
            rx,
            o,
            v5::AsyncClient,
            v5::Event::Incoming,
            v5::Incoming,
            five::QoS,
            |t: &bytes::Bytes| String::from_utf8_lossy(t).into_owned(),
            |e: &v5::ConnectionError| explain(e.to_string())
        )
    } else {
        let mut o = rumqttc::MqttOptions::new(id, host.clone(), port);
        o.set_keep_alive(alive).set_clean_session(s.settings.mqtt_clean).set_transport(transport).set_max_packet_size(limit, limit);
        if let Some((user, password)) = login {
            o.set_credentials(user, password);
        }
        if !will.is_empty() {
            let qos = rumqttc::qos(s.settings.mqtt_will_qos).unwrap_or(rumqttc::QoS::AtMostOnce);
            o.set_last_will(rumqttc::LastWill::new(will, s.settings.mqtt_will_message.clone(), qos, s.settings.mqtt_will_retain));
        }
        session!(
            log,
            s,
            rx,
            o,
            rumqttc::AsyncClient,
            rumqttc::Event::Incoming,
            rumqttc::Incoming,
            rumqttc::QoS,
            |t: &String| t.clone(),
            |e: &rumqttc::ConnectionError| explain(e.to_string())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_addresses() {
        assert_eq!(broker("mqtt://localhost").unwrap(), ("localhost".into(), 1883, false));
        assert_eq!(broker("mqtts://b.dev/x").unwrap(), ("b.dev".into(), 8883, true));
        assert_eq!(broker("127.0.0.1:99").unwrap(), ("127.0.0.1".into(), 99, false));
        assert!(broker("ws://x").is_err());
    }
}
