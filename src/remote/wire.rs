//! Noise über TCP: Handshake (Muster XX — beide Seiten weisen sich mit ihrem statischen Schlüssel
//! aus), danach verschlüsselte Nachrichten. Jede Noise-Nachricht steht mit zwei Bytes Länge davor im
//! Strom (höchstens 65535 Bytes). Eine Anwendungsnachricht beginnt mit vier Bytes Länge und darf über
//! mehrere Noise-Nachrichten gehen; jede beginnt in einer neuen.
//!
//! Lesen und Schreiben laufen in eigenen Threads. Dafür der zustandslose Transport von `snow`: jede
//! Richtung zählt ihre Nonce selbst, der Schlüsselzustand wird nur gelesen.

use std::{
    io::{BufReader, Read, Write},
    net::TcpStream,
    sync::Arc,
    time::Duration,
};

use anyhow::{bail, Context, Result};
use snow::{params::NoiseParams, StatelessTransportState};

use super::config::Identity;

const PATTERN: &str = "Noise_XX_25519_ChaChaPoly_SHA256";
/// Bindet den Handshake an dieses Protokoll. Bleibt ab jetzt gleich: Die Fassung steht in `Hello`
/// (`proto::PROTOCOL`), damit ein Unterschied eine verständliche Meldung ergibt statt eines
/// gescheiterten Handshakes.
const PROLOGUE: &[u8] = b"claude-tui remote 3";
const MAX_FRAME: usize = u16::MAX as usize;
const TAG_LEN: usize = 16;
const MAX_PLAIN: usize = MAX_FRAME - TAG_LEN;
/// Größte Anwendungsnachricht; Dateien gehen in Teilstücken weit darunter.
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;

pub fn params() -> NoiseParams {
    // Fester, gültiger Mustername: kann nur scheitern, wenn `snow` das Muster nicht mehr kennt.
    PATTERN.parse().expect("Noise pattern is valid")
}

/// Schreibende Hälfte einer Verbindung.
pub struct Writer {
    stream: TcpStream,
    transport: Arc<StatelessTransportState>,
    nonce: u64,
    buf: Vec<u8>,
}

/// Lesende Hälfte einer Verbindung.
pub struct Reader {
    stream: BufReader<TcpStream>,
    transport: Arc<StatelessTransportState>,
    nonce: u64,
    buf: Vec<u8>,
}

/// Aufgebaute Verbindung: beide Hälften und der öffentliche Schlüssel der Gegenseite.
pub struct Connection {
    pub reader: Reader,
    pub writer: Writer,
    pub remote_key: Vec<u8>,
}

/// Handshake als Client (Initiator).
pub fn connect(stream: TcpStream, identity: &Identity) -> Result<Connection> {
    let mut noise = snow::Builder::new(params())
        .local_private_key(&identity.private)?
        .prologue(PROLOGUE)?
        .build_initiator()?;
    let mut stream = stream;
    let mut buf = vec![0u8; MAX_FRAME];
    let mut payload = vec![0u8; MAX_FRAME];
    // -> e
    let n = noise.write_message(&[], &mut buf)?;
    write_frame(&mut stream, &buf[..n])?;
    // <- e, ee, s, es
    let frame = read_frame(&mut stream)?;
    noise
        .read_message(&frame, &mut payload)
        .context("handshake failed")?;
    // -> s, se
    let n = noise.write_message(&[], &mut buf)?;
    write_frame(&mut stream, &buf[..n])?;
    finish(stream, noise)
}

/// Handshake als Server (Responder).
pub fn accept(stream: TcpStream, identity: &Identity) -> Result<Connection> {
    let mut noise = snow::Builder::new(params())
        .local_private_key(&identity.private)?
        .prologue(PROLOGUE)?
        .build_responder()?;
    let mut stream = stream;
    let mut buf = vec![0u8; MAX_FRAME];
    let mut payload = vec![0u8; MAX_FRAME];
    let frame = read_frame(&mut stream)?;
    noise
        .read_message(&frame, &mut payload)
        .context("handshake failed")?;
    let n = noise.write_message(&[], &mut buf)?;
    write_frame(&mut stream, &buf[..n])?;
    let frame = read_frame(&mut stream)?;
    noise
        .read_message(&frame, &mut payload)
        .context("handshake failed")?;
    finish(stream, noise)
}

fn finish(stream: TcpStream, noise: snow::HandshakeState) -> Result<Connection> {
    let remote_key = noise
        .get_remote_static()
        .context("peer sent no key")?
        .to_vec();
    let transport = Arc::new(noise.into_stateless_transport_mode()?);
    let read_half = stream.try_clone().context("cannot share the connection")?;
    Ok(Connection {
        reader: Reader {
            stream: BufReader::new(read_half),
            transport: Arc::clone(&transport),
            nonce: 0,
            buf: vec![0u8; MAX_FRAME],
        },
        writer: Writer {
            stream,
            transport,
            nonce: 0,
            buf: vec![0u8; MAX_FRAME],
        },
        remote_key,
    })
}

impl Writer {
    pub fn send(&mut self, message: &[u8]) -> Result<()> {
        if message.len() > MAX_MESSAGE {
            bail!("message too large ({} bytes)", message.len());
        }
        let mut data = Vec::with_capacity(message.len() + 4);
        data.extend_from_slice(&(message.len() as u32).to_be_bytes());
        data.extend_from_slice(message);
        for chunk in data.chunks(MAX_PLAIN) {
            let n = self
                .transport
                .write_message(self.nonce, chunk, &mut self.buf)?;
            self.nonce += 1;
            write_frame(&mut self.stream, &self.buf[..n])?;
        }
        self.stream.flush()?;
        Ok(())
    }

    /// Beendet die Verbindung in beide Richtungen; der Lese-Thread kehrt dann zurück.
    pub fn shutdown(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    /// Zeitgrenze fürs Schreiben. Unter Windows gilt sie nur für dieses Handle, nicht für Klone
    /// derselben Verbindung — deshalb setzt sie jede Hälfte selbst.
    pub fn set_timeout(&self, timeout: Duration) {
        let _ = self.stream.set_write_timeout(Some(timeout));
    }
}

impl Reader {
    /// Zeitgrenze fürs Lesen (siehe [`Writer::set_timeout`]).
    pub fn set_timeout(&self, timeout: Duration) {
        let _ = self.stream.get_ref().set_read_timeout(Some(timeout));
    }

    /// Nächste Anwendungsnachricht; scheitert bei Verbindungsende, Zeitüberschreitung oder
    /// verfälschten Daten.
    pub fn recv(&mut self) -> Result<Vec<u8>> {
        let mut data: Vec<u8> = Vec::new();
        let mut expected: Option<usize> = None;
        loop {
            let frame = read_frame(&mut self.stream)?;
            let n = self
                .transport
                .read_message(self.nonce, &frame, &mut self.buf)
                .context("message could not be decrypted")?;
            self.nonce += 1;
            data.extend_from_slice(&self.buf[..n]);
            if expected.is_none() && data.len() >= 4 {
                let length = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
                if length > MAX_MESSAGE {
                    bail!("message too large ({length} bytes)");
                }
                expected = Some(length);
            }
            if let Some(length) = expected {
                if data.len() >= length + 4 {
                    if data.len() > length + 4 {
                        bail!("message longer than announced");
                    }
                    data.drain(..4);
                    return Ok(data);
                }
            }
        }
    }
}

fn write_frame(stream: &mut impl Write, frame: &[u8]) -> Result<()> {
    let length = u16::try_from(frame.len()).context("frame too large")?;
    stream.write_all(&length.to_be_bytes())?;
    stream.write_all(frame)?;
    Ok(())
}

fn read_frame(stream: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0u8; 2];
    stream.read_exact(&mut length)?;
    let mut frame = vec![0u8; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    fn identity() -> Identity {
        let pair = snow::Builder::new(params())
            .generate_keypair()
            .expect("Schlüssel");
        Identity {
            private: pair.private,
            public: pair.public,
        }
    }

    #[test]
    fn handshake_exchanges_keys_and_messages_of_any_size() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("Port");
        let addr = listener.local_addr().expect("Adresse");
        let server_id = identity();
        let client_id = identity();
        let server_public = server_id.public.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("annehmen");
            let mut conn = accept(stream, &server_id).expect("Handshake");
            let message = conn.reader.recv().expect("lesen");
            conn.writer.send(&message).expect("zurück");
            conn.remote_key
        });
        let stream = TcpStream::connect(addr).expect("verbinden");
        let mut conn = connect(stream, &client_id).expect("Handshake");
        assert_eq!(conn.remote_key, server_public);
        // Größer als eine Noise-Nachricht: geht über mehrere.
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        conn.writer.send(&big).expect("senden");
        assert_eq!(conn.reader.recv().expect("lesen"), big);
        assert_eq!(server.join().expect("Server"), client_id.public);
    }

    #[test]
    fn tampered_data_is_rejected() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("Port");
        let addr = listener.local_addr().expect("Adresse");
        let server_id = identity();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("annehmen");
            let mut conn = accept(stream, &server_id).expect("Handshake");
            conn.reader.recv().is_err()
        });
        let stream = TcpStream::connect(addr).expect("verbinden");
        let mut raw = stream.try_clone().expect("Kopie");
        let _conn = connect(stream, &identity()).expect("Handshake");
        // Eine Nachricht ohne gültigen Schlüssel: Länge 20, Müll.
        write_frame(&mut raw, &[7u8; 20]).expect("schreiben");
        assert!(server.join().expect("Server"));
    }
}
