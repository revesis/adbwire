//! Network bootstrap enrollment protocol client.
//! The server is authenticated with TLS 1.3 and a pinned server public key;
//! the single-use invitation token authorizes certificate issuance.
use adbwire_transport::EnrollmentClientEndpoint;
use rustls_pki_types::CertificateDer;
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("enrollment I/O failed")]
    Io(#[from] std::io::Error),
    #[error("enrollment transport failed")]
    Transport(#[from] adbwire_transport::Error),
    #[error("enrollment timed out")]
    Timeout,
    #[error("enrollment server rejected the request: {code}")]
    Rejected { code: String, message: String },
    #[error("invalid enrollment response")]
    Protocol,
}

pub struct EnrollPayload {
    pub token: Vec<u8>,
    pub device_id: [u8; 32],
    pub device_name: String,
    pub membership_csr: Vec<u8>,
    pub inner_csr: Vec<u8>,
}

pub struct EnrollmentBundle {
    pub membership_spki: Vec<u8>,
    pub inner_spki: Vec<u8>,
    pub membership_certificate: Vec<u8>,
    pub inner_certificate: Vec<u8>,
    pub ca_certificate: Vec<u8>,
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

fn decode_hex(value: &str, max_bytes: usize) -> Option<Vec<u8>> {
    if value.is_empty() || !value.len().is_multiple_of(2) || value.len() / 2 > max_bytes {
        return None;
    }
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        output.push(((high << 4) | low) as u8);
    }
    Some(output)
}

pub async fn enroll(
    address: SocketAddr,
    roots: Vec<CertificateDer<'static>>,
    server_name: &str,
    server_pin: &[u8],
    payload: &EnrollPayload,
) -> Result<EnrollmentBundle, Error> {
    let endpoint = EnrollmentClientEndpoint::new(roots, server_name, server_pin)
        .map_err(|_| Error::Protocol)?;
    let stream = TcpStream::connect(address).await?;
    let mut channel = timeout(Duration::from_secs(5), endpoint.connect_async(stream))
        .await
        .map_err(|_| Error::Timeout)??;
    let request = serde_json::to_vec(&json!({
        "token": encode_hex(&payload.token),
        "device_id": encode_hex(&payload.device_id),
        "device_name": payload.device_name,
        "membership_csr": encode_hex(&payload.membership_csr),
        "inner_csr": encode_hex(&payload.inner_csr)
    }))
    .map_err(|_| Error::Protocol)?;
    let mut line = request;
    line.push(b'\n');
    channel.write_all(&line).await?;
    channel.flush().await?;
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = timeout(Duration::from_secs(5), channel.read(&mut chunk))
            .await
            .map_err(|_| Error::Timeout)??;
        if read == 0 {
            return Err(Error::Protocol);
        }
        response.extend_from_slice(&chunk[..read]);
        if response.len() > MAX_RESPONSE {
            return Err(Error::Protocol);
        }
        if response.contains(&b'\n') {
            break;
        }
    }
    let Some(end) = response.iter().position(|byte| *byte == b'\n') else {
        return Err(Error::Protocol);
    };
    let value: Value = serde_json::from_slice(&response[..end]).map_err(|_| Error::Protocol)?;
    if value.get("ok") != Some(&Value::Bool(true)) {
        let code = value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("enroll_rejected")
            .to_string();
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("enrollment rejected")
            .to_string();
        return Err(Error::Rejected { code, message });
    }
    let field = |name: &str, max: usize| {
        value
            .get(name)
            .and_then(Value::as_str)
            .and_then(|text| decode_hex(text, max))
            .ok_or(Error::Protocol)
    };
    Ok(EnrollmentBundle {
        membership_spki: field("membership_spki", 4096)?,
        inner_spki: field("inner_spki", 4096)?,
        membership_certificate: field("membership_certificate", 16 * 1024)?,
        inner_certificate: field("inner_certificate", 16 * 1024)?,
        ca_certificate: field("ca_certificate", 16 * 1024)?,
    })
}
