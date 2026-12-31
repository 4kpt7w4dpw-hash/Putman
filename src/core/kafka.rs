//! Small Kafka client: lists topics, sends messages and reads them. Speaks the oldest protocol
//! versions that brokers from 0.11 up to 4.x still accept.

use std::collections::BTreeMap;
use std::io::Read;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::items::KafkaRequest;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ANSWER: usize = 64 * 1024 * 1024;

trait Stream: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send> Stream for T {}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub partition: i32,
    pub offset: i64,
    /// Milliseconds since 1970.
    pub timestamp: i64,
    pub key: Option<String>,
    pub value: Option<String>,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Topic {
    pub name: String,
    pub partitions: usize,
}

// ------------------------------------------------------------------ Encoding

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn i8(&mut self, v: i8) -> &mut Self {
        self.0.push(v as u8);
        self
    }
    fn i16(&mut self, v: i16) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn i64(&mut self, v: i64) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }
    fn str(&mut self, v: &str) -> &mut Self {
        self.i16(v.len() as i16);
        self.0.extend(v.as_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.i32(v.len() as i32);
        self.0.extend(v);
        self
    }
    fn varint(&mut self, v: i64) -> &mut Self {
        let mut n = ((v << 1) ^ (v >> 63)) as u64;
        while n >= 0x80 {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
        self
    }
    fn var_bytes(&mut self, v: Option<&[u8]>) -> &mut Self {
        self.varint(v.map_or(-1, |v| v.len() as i64));
        self.0.extend(v.unwrap_or_default());
        self
    }
}

struct In<'a>(&'a [u8]);

type Res<T> = Result<T, String>;

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if self.0.len() < n {
            return Err("The broker's answer ended too early".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn number<const N: usize>(&mut self) -> Res<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("taken above"))
    }
    fn i8(&mut self) -> Res<i8> {
        Ok(i8::from_be_bytes(self.number()?))
    }
    fn i16(&mut self) -> Res<i16> {
        Ok(i16::from_be_bytes(self.number()?))
    }
    fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.number()?))
    }
    fn i64(&mut self) -> Res<i64> {
        Ok(i64::from_be_bytes(self.number()?))
    }
    fn str(&mut self) -> Res<String> {
        let n = self.i16()?;
        Ok(String::from_utf8_lossy(self.take(n.max(0) as usize)?).into_owned())
    }
    fn bytes(&mut self) -> Res<&'a [u8]> {
        let n = self.i32()?;
        self.take(n.max(0) as usize)
    }
    fn list<T>(&mut self, mut one: impl FnMut(&mut Self) -> Res<T>) -> Res<Vec<T>> {
        let n = self.i32()?;
        (0..n.max(0)).map(|_| one(self)).collect()
    }
    fn varint(&mut self) -> Res<i64> {
        let (mut n, mut shift) = (0u64, 0);
        loop {
            let b = self.take(1)?[0];
            n |= u64::from(b & 0x7f).checked_shl(shift).unwrap_or(0);
            if b < 0x80 {
                return Ok((n >> 1) as i64 ^ -((n & 1) as i64));
            }
            shift += 7;
            if shift > 63 {
                return Err("The broker sent a number that is too long".into());
            }
        }
    }
    fn var_bytes(&mut self) -> Res<Option<&'a [u8]>> {
        let n = self.varint()?;
        if n < 0 { Ok(None) } else { self.take(n as usize).map(Some) }
    }
}

fn crc32c(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in data {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0x82F6_3B78 } else { crc >> 1 };
        }
    }
    !crc
}

/// Hash of the Java client, so a key lands on the same partition as from other programs.
fn murmur2(data: &[u8]) -> i32 {
    const M: u32 = 0x5bd1_e995;
    let mut h = 0x9747_b28c_u32 ^ data.len() as u32;
    let chunks = data.chunks_exact(4);
    let rest = chunks.remainder();
    for c in chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]).wrapping_mul(M);
        k = (k ^ (k >> 24)).wrapping_mul(M);
        h = h.wrapping_mul(M) ^ k;
    }
    if !rest.is_empty() {
        for (i, b) in rest.iter().enumerate() {
            h ^= u32::from(*b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h = (h ^ (h >> 13)).wrapping_mul(M);
    (h ^ (h >> 15)) as i32
}

fn encode_batch(m: &Message) -> Vec<u8> {
    let mut record = Out::default();
    record.i8(0).varint(0).varint(0).var_bytes(m.key.as_ref().map(String::as_bytes)).var_bytes(m.value.as_ref().map(String::as_bytes));
    record.varint(m.headers.len() as i64);
    for (k, v) in &m.headers {
        record.var_bytes(Some(k.as_bytes())).var_bytes(Some(v.as_bytes()));
    }
    let mut body = Out::default();
    // Attributes, last offset, first and last time, no producer id, one record.
    body.i16(0).i32(0).i64(m.timestamp).i64(m.timestamp).i64(-1).i16(-1).i32(-1).i32(1);
    body.varint(record.0.len() as i64).0.extend(&record.0);
    let mut batch = Out::default();
    batch.i64(0).i32(body.0.len() as i32 + 9).i32(-1).i8(2).i32(crc32c(&body.0) as i32).0.extend(&body.0);
    batch.0
}

fn decode_batches(mut data: &[u8], partition: i32, from: i64) -> Res<Vec<Message>> {
    let mut out = Vec::new();
    // The last batch may be cut off; it comes again with the next fetch.
    while data.len() > 17 {
        let mut head = In(data);
        let (base, length) = (head.i64()?, head.i32()?.max(0) as usize);
        if head.0.len() < length {
            break;
        }
        let mut batch = In(head.take(length)?);
        data = head.0;
        batch.i32()?;
        if batch.i8()? != 2 {
            return Err("These messages were written in a format older than Kafka 0.11".into());
        }
        batch.i32()?;
        let attributes = batch.i16()?;
        batch.i32()?;
        let first_time = batch.i64()?;
        batch.take(8 + 8 + 2 + 4)?;
        let count = batch.i32()?;
        let unpacked;
        let mut records = match attributes & 7 {
            0 => batch,
            1 => {
                let mut buf = Vec::new();
                flate2::read::GzDecoder::new(batch.0).take(MAX_ANSWER as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
                unpacked = buf;
                In(&unpacked)
            }
            n => {
                let name = ["snappy", "lz4", "zstd"].get(n as usize - 2).unwrap_or(&"unknown");
                return Err(format!("Messages of this topic are compressed with {name}, which PutMan cannot read yet"));
            }
        };
        // Marks of transactions are not messages.
        if attributes & 0x20 != 0 {
            continue;
        }
        for _ in 0..count {
            let n = records.varint()?;
            let mut r = In(records.take(n.max(0) as usize)?);
            r.i8()?;
            let (time, offset) = (r.varint()?, r.varint()?);
            let text = |b: Option<&[u8]>| b.map(|b| String::from_utf8_lossy(b).into_owned());
            let (key, value) = (text(r.var_bytes()?), text(r.var_bytes()?));
            let mut headers = Vec::new();
            for _ in 0..r.varint()? {
                headers.push((text(r.var_bytes()?).unwrap_or_default(), text(r.var_bytes()?).unwrap_or_default()));
            }
            if base + offset >= from {
                out.push(Message { partition, offset: base + offset, timestamp: first_time + time, key, value, headers });
            }
        }
    }
    Ok(out)
}

fn check(code: i16) -> Res<()> {
    let text = match code {
        0 => return Ok(()),
        1 => "The offset is out of range",
        3 => "The topic or partition does not exist",
        5 => "The partition has no leader right now",
        6 => "Another broker leads this partition now",
        7 => "The broker did not answer in time",
        10 => "The message is larger than the broker allows",
        17 => "The topic name is not valid",
        19 | 20 => "Not enough replicas are in sync",
        29 => "This user may not access the topic",
        31 => "This user may not access the cluster",
        33 => "The broker does not offer this sign-in method",
        35 => "The broker does not support this protocol version",
        58 => "Sign-in failed. Check the user and password",
        87 => "The broker rejected the message",
        _ => return Err(format!("The broker answered with error {code}")),
    };
    Err(text.into())
}

// ------------------------------------------------------------------ Connection

struct Connection {
    stream: Pin<Box<dyn Stream>>,
    next: i32,
}

impl Connection {
    async fn open(req: &KafkaRequest, host: &str, port: u16) -> Res<Self> {
        let at = format!("{host}:{port}");
        let tcp = tokio::time::timeout(TIMEOUT, TcpStream::connect((host, port)))
            .await
            .map_err(|_| format!("{at} did not answer"))?
            .map_err(|e| format!("{at}: {e}"))?;
        let _ = tcp.set_nodelay(true);
        let stream: Pin<Box<dyn Stream>> = if req.tls {
            let roots = tokio_rustls::rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
            let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
            let tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp);
            Box::pin(tokio::time::timeout(TIMEOUT, tls).await.map_err(|_| format!("{at}: TLS took too long"))?.map_err(|e| format!("{at}: {e}"))?)
        } else {
            Box::pin(tcp)
        };
        let mut c = Self { stream, next: 0 };
        if req.auth != "none" && !req.auth.is_empty() {
            c.sign_in(req).await?;
        }
        Ok(c)
    }

    async fn call(&mut self, key: i16, version: i16, body: &Out) -> Res<Vec<u8>> {
        self.next += 1;
        let mut msg = Out::default();
        msg.i16(key).i16(version).i32(self.next).str("putman").0.extend(&body.0);
        let mut framed = Out::default();
        framed.bytes(&msg.0);
        let exchange = async {
            self.stream.write_all(&framed.0).await?;
            self.stream.flush().await?;
            let size = self.stream.read_i32().await?;
            if !(4..=MAX_ANSWER as i32).contains(&size) {
                return Err(std::io::Error::other("this does not look like a Kafka broker"));
            }
            let mut answer = vec![0; size as usize];
            self.stream.read_exact(&mut answer).await?;
            Ok(answer.split_off(4))
        };
        match tokio::time::timeout(TIMEOUT + Duration::from_secs(5), exchange).await {
            Err(_) => Err("The broker did not answer in time".into()),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                Err("The broker closed the connection. It may expect TLS or a sign-in.".into())
            }
            Ok(r) => r.map_err(|e| e.to_string()),
        }
    }

    async fn sasl(&mut self, data: &[u8]) -> Res<Vec<u8>> {
        let mut body = Out::default();
        body.bytes(data);
        let answer = self.call(36, 0, &body).await?;
        let mut r = In(&answer);
        let (code, text) = (r.i16()?, r.str()?);
        check(code).map_err(|e| if text.is_empty() { e } else { format!("{e} ({text})") })?;
        Ok(r.bytes()?.to_vec())
    }

    async fn sign_in(&mut self, req: &KafkaRequest) -> Res<()> {
        let mechanism = req.auth.to_uppercase();
        let mut body = Out::default();
        body.str(&mechanism);
        let answer = self.call(17, 1, &body).await?;
        let mut r = In(&answer);
        let code = r.i16()?;
        let offered = r.list(In::str)?;
        check(code).map_err(|e| format!("{e}. It offers {}", offered.join(", ")))?;
        if mechanism == "PLAIN" {
            return self.sasl(format!("\0{}\0{}", req.user, req.password).as_bytes()).await.map(|_| ());
        }
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let first = format!("n={},r={nonce}", req.user.replace('=', "=3D").replace(',', "=2C"));
        let server = self.sasl(format!("n,,{first}").as_bytes()).await?;
        let server = String::from_utf8_lossy(&server).into_owned();
        let (last, signature) = if mechanism.ends_with("512") {
            scram::<Sha512>(&req.password, &nonce, &first, &server)?
        } else {
            scram::<Sha256>(&req.password, &nonce, &first, &server)?
        };
        let end = self.sasl(last.as_bytes()).await?;
        if String::from_utf8_lossy(&end) != format!("v={signature}") {
            return Err("The broker could not prove that it knows the password".into());
        }
        Ok(())
    }
}

/// Final message of a SCRAM sign-in and the signature the server must answer with.
fn scram<D: Hash>(password: &str, nonce: &str, first: &str, server: &str) -> Res<(String, String)> {
    let part = |k: &str| server.split(',').find_map(|p| p.strip_prefix(k)).unwrap_or_default();
    let (combined, salt, rounds) = (part("r="), part("s="), part("i=").parse::<u32>().unwrap_or(0));
    if !combined.starts_with(nonce) || rounds == 0 || rounds > 1_000_000 {
        return Err("The broker's sign-in answer is not valid".into());
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let salt = b64.decode(salt).map_err(|e| e.to_string())?;
    let mut u = D::mac(password.as_bytes(), &[&salt[..], &[0, 0, 0, 1]].concat());
    let mut salted = u.clone();
    for _ in 1..rounds {
        u = D::mac(password.as_bytes(), &u);
        salted.iter_mut().zip(&u).for_each(|(a, b)| *a ^= b);
    }
    let client_key = D::mac(&salted, b"Client Key");
    let without_proof = format!("c=biws,r={combined}");
    let auth = format!("{first},{server},{without_proof}");
    let signature = D::mac(&D::hash(&client_key), auth.as_bytes());
    let proof: Vec<u8> = client_key.iter().zip(&signature).map(|(a, b)| a ^ b).collect();
    let server_signature = D::mac(&D::mac(&salted, b"Server Key"), auth.as_bytes());
    Ok((format!("{without_proof},p={}", b64.encode(proof)), b64.encode(server_signature)))
}

trait Hash {
    fn mac(key: &[u8], data: &[u8]) -> Vec<u8>;
    fn hash(data: &[u8]) -> Vec<u8>;
}

macro_rules! hash {
    ($t:ty) => {
        impl Hash for $t {
            fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
                let mut m = <Hmac<$t> as Mac>::new_from_slice(key).expect("any key length works");
                m.update(data);
                m.finalize().into_bytes().to_vec()
            }
            fn hash(data: &[u8]) -> Vec<u8> {
                <$t>::digest(data).to_vec()
            }
        }
    };
}
hash!(Sha256);
hash!(Sha512);

// ------------------------------------------------------------------ Calls

struct Meta {
    brokers: BTreeMap<i32, (String, u16)>,
    /// Name, error and the leader of every partition.
    topics: Vec<(String, i16, BTreeMap<i32, i32>)>,
}

/// Connects to the first broker that answers.
async fn connect(req: &KafkaRequest) -> Res<Connection> {
    let mut problem = "Enter a broker such as localhost:9092".to_string();
    for broker in req.brokers.split([',', ' ', ';']).map(str::trim).filter(|b| !b.is_empty()) {
        let (host, port) = broker.rsplit_once(':').unwrap_or((broker, "9092"));
        let Ok(port) = port.parse() else {
            problem = format!("{broker} has no valid port");
            continue;
        };
        match Connection::open(req, host.trim_matches(['[', ']']), port).await {
            Ok(c) => return Ok(c),
            Err(e) => problem = e,
        }
    }
    Err(problem)
}

async fn metadata(c: &mut Connection, topic: Option<&str>) -> Res<Meta> {
    let mut body = Out::default();
    match topic {
        Some(t) => body.i32(1).str(t),
        None => body.i32(-1),
    };
    let answer = c.call(3, 1, &body).await?;
    let mut r = In(&answer);
    let brokers = r.list(|r| {
        let broker = (r.i32()?, (r.str()?, r.i32()? as u16));
        r.str()?;
        Ok(broker)
    })?;
    r.i32()?;
    let topics = r.list(|r| {
        let (code, name) = (r.i16()?, r.str()?);
        r.i8()?;
        let leaders = r.list(|r| {
            r.i16()?;
            let leader = (r.i32()?, r.i32()?);
            r.list(In::i32)?;
            r.list(In::i32)?;
            Ok(leader)
        })?;
        Ok((name, code, leaders.into_iter().collect()))
    })?;
    Ok(Meta { brokers: brokers.into_iter().collect(), topics })
}

/// Topics of the cluster by name, without Kafka's own.
pub async fn topics(req: &KafkaRequest) -> Res<Vec<Topic>> {
    let mut c = connect(req).await?;
    let mut all: Vec<Topic> = metadata(&mut c, None)
        .await?
        .topics
        .into_iter()
        .filter(|t| !t.0.starts_with("__"))
        .map(|t| Topic { name: t.0, partitions: t.2.len() })
        .collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(all)
}

async fn topic_meta(req: &KafkaRequest) -> Res<(Meta, BTreeMap<i32, i32>)> {
    let topic = req.topic.trim();
    if topic.is_empty() {
        return Err("Enter a topic".into());
    }
    let mut c = connect(req).await?;
    for attempt in 0..5 {
        let meta = metadata(&mut c, Some(topic)).await?;
        let (_, code, leaders) = meta.topics.first().cloned().ok_or("The broker does not know this topic")?;
        // A topic made on first use needs a moment.
        if code == 5 && attempt < 4 || leaders.is_empty() && code == 0 {
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }
        check(code)?;
        return Ok((meta, leaders));
    }
    Err("The topic has no leader yet. Try again.".into())
}

async fn to_leader(req: &KafkaRequest, meta: &Meta, leader: i32) -> Res<Connection> {
    let (host, port) = meta.brokers.get(&leader).ok_or("The partition has no leader right now")?;
    Connection::open(req, host, *port).await
}

/// Sends one message. Returns it with its partition and offset.
pub async fn produce(req: &KafkaRequest) -> Res<Message> {
    let (meta, leaders) = topic_meta(req).await?;
    let ids: Vec<i32> = leaders.keys().copied().collect();
    let key = (!req.key.is_empty()).then(|| req.key.clone());
    let now = chrono::Utc::now().timestamp_millis();
    let pick = match &key {
        Some(k) => (murmur2(k.as_bytes()) & i32::MAX) as usize,
        None => now as usize,
    };
    let partition = req.partition.unwrap_or(ids[pick % ids.len()]);
    let leader = *leaders.get(&partition).ok_or_else(|| format!("The topic has no partition {partition}"))?;
    let mut m = Message {
        partition,
        offset: 0,
        timestamp: now,
        key,
        value: Some(req.value.clone()),
        headers: req.headers.iter().filter(|(k, _)| !k.is_empty()).cloned().collect(),
    };
    let mut body = Out::default();
    // No transaction, wait for all replicas.
    body.i16(-1).i16(-1).i32(10_000).i32(1).str(req.topic.trim()).i32(1).i32(partition).bytes(&encode_batch(&m));
    let answer = to_leader(req, &meta, leader).await?.call(0, 3, &body).await?;
    let mut r = In(&answer);
    r.i32()?;
    r.str()?;
    r.i32()?;
    r.i32()?;
    check(r.i16()?)?;
    m.offset = r.i64()?;
    Ok(m)
}

/// Reads messages until the task is dropped, handing on every batch. The first, empty batch
/// tells that the consumer is ready.
pub async fn consume(req: &KafkaRequest, mut on: impl FnMut(Vec<Message>)) -> Res<()> {
    let (meta, leaders) = topic_meta(req).await?;
    let topic = req.topic.trim();
    // One connection per broker, each with its partitions and their next offset.
    let mut readers: Vec<(Connection, BTreeMap<i32, i64>)> = Vec::new();
    let mut by_leader: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for (p, leader) in leaders.iter().filter(|(p, _)| req.partition.is_none_or(|want| want == **p)) {
        by_leader.entry(*leader).or_default().push(*p);
    }
    if by_leader.is_empty() {
        return Err("The topic does not have this partition".into());
    }
    for (leader, parts) in by_leader {
        let mut c = to_leader(req, &meta, leader).await?;
        let mut body = Out::default();
        body.i32(-1).i32(1).str(topic).i32(parts.len() as i32);
        for p in &parts {
            body.i32(*p).i64(if req.from_start { -2 } else { -1 });
        }
        let answer = c.call(2, 1, &body).await?;
        let mut r = In(&answer);
        r.i32()?;
        r.str()?;
        let offsets = r.list(|r| {
            let p = r.i32()?;
            check(r.i16()?)?;
            r.i64()?;
            Ok((p, r.i64()?))
        })?;
        readers.push((c, offsets.into_iter().collect()));
    }
    on(Vec::new());
    loop {
        for (c, offsets) in &mut readers {
            let mut body = Out::default();
            body.i32(-1).i32(400).i32(1).i32(8 * 1024 * 1024).i8(1).i32(1).str(topic).i32(offsets.len() as i32);
            for (p, at) in offsets.iter() {
                body.i32(*p).i64(*at).i32(2 * 1024 * 1024);
            }
            let answer = c.call(1, 4, &body).await?;
            let mut r = In(&answer);
            r.i32()?;
            let parts = r.list(|r| {
                r.str()?;
                r.list(|r| {
                    let p = r.i32()?;
                    let code = r.i16()?;
                    r.i64()?;
                    r.i64()?;
                    r.list(|r| Ok((r.i64()?, r.i64()?)))?;
                    let data = r.bytes()?;
                    check(code)?;
                    Ok((p, data))
                })
            })?;
            let mut fresh = Vec::new();
            for (p, data) in parts.into_iter().flatten() {
                let Some(at) = offsets.get_mut(&p) else { continue };
                let found = decode_batches(data, p, *at)?;
                if let Some(last) = found.last() {
                    *at = last.offset + 1;
                }
                fresh.extend(found);
            }
            if !fresh.is_empty() {
                fresh.sort_by_key(|m| m.timestamp);
                on(fresh);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(murmur2(b"21"), -973_932_308);
        assert_eq!(murmur2(b"foobar"), -790_332_482);
        assert_eq!(murmur2(b"a-little-bit-long-string"), -985_981_536);
        // RFC 7677.
        let (last, server) = scram::<Sha256>(
            "pencil",
            "rOprNGfwEbeRWgbNEkqO",
            "n=user,r=rOprNGfwEbeRWgbNEkqO",
            "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096",
        )
        .unwrap();
        assert!(last.ends_with("p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="));
        assert_eq!(server, "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=");
    }

    #[test]
    fn a_batch_survives_the_way_there_and_back() {
        let m = Message { offset: 5, timestamp: 1_700_000_000_000, key: Some("ä".into()), value: None, headers: vec![("a".into(), "b".into())], partition: 2 };
        let mut data = encode_batch(&m);
        data[..8].copy_from_slice(&5i64.to_be_bytes());
        // A second batch that is cut off.
        data.extend(encode_batch(&m).into_iter().take(40));
        assert_eq!(decode_batches(&data, 2, 0).unwrap(), std::slice::from_ref(&m));
        assert!(decode_batches(&data, 2, 6).unwrap().is_empty());
    }

    /// Broker with one topic of one partition that keeps the last batch.
    async fn broker() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stored = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let stored = stored.clone();
                tokio::spawn(async move {
                    while let Ok(size) = s.read_i32().await {
                        let mut buf = vec![0; size as usize];
                        s.read_exact(&mut buf).await.unwrap();
                        let mut r = In(&buf);
                        let (key, _, id) = (r.i16().unwrap(), r.i16().unwrap(), r.i32().unwrap());
                        r.str().unwrap();
                        let mut out = Out::default();
                        out.i32(id);
                        match key {
                            3 => {
                                out.i32(1).i32(1).str("127.0.0.1").i32(i32::from(port)).i16(-1).i32(1);
                                out.i32(1).i16(0).str("t").i8(0).i32(1).i16(0).i32(0).i32(1).i32(0).i32(0);
                            }
                            0 => {
                                r.i16().unwrap();
                                r.i16().unwrap();
                                r.take(8).unwrap();
                                r.str().unwrap();
                                r.take(4).unwrap();
                                r.i32().unwrap();
                                *stored.lock().unwrap() = r.bytes().unwrap().to_vec();
                                out.i32(1).str("t").i32(1).i32(0).i16(0).i64(0).i64(-1).i32(0);
                            }
                            2 => {
                                out.i32(1).str("t").i32(1).i32(0).i16(0).i64(-1).i64(0);
                            }
                            _ => {
                                tokio::time::sleep(Duration::from_millis(20)).await;
                                let data = stored.lock().unwrap().clone();
                                out.i32(0).i32(1).str("t").i32(1).i32(0).i16(0).i64(1).i64(1).i32(-1).bytes(&data);
                            }
                        }
                        let mut framed = Out::default();
                        framed.bytes(&out.0);
                        s.write_all(&framed.0).await.unwrap();
                    }
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn messages_go_out_and_come_back() {
        let port = broker().await;
        let req = KafkaRequest {
            brokers: format!("127.0.0.1:{port}"),
            topic: "t".into(),
            key: "k".into(),
            value: "hello".into(),
            from_start: true,
            ..Default::default()
        };
        assert_eq!(topics(&req).await.unwrap(), [Topic { name: "t".into(), partitions: 1 }]);
        produce(&req).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reader = tokio::spawn(async move { consume(&req, move |m| tx.send(m).unwrap()).await });
        assert!(rx.recv().await.unwrap().is_empty());
        let got = rx.recv().await.unwrap();
        assert_eq!((got.len(), got[0].value.as_deref(), got[0].key.as_deref()), (1, Some("hello"), Some("k")));
        // The next offset moved on, so the same message is not shown twice.
        assert!(tokio::time::timeout(Duration::from_millis(100), rx.recv()).await.is_err());
        reader.abort();
    }
}
