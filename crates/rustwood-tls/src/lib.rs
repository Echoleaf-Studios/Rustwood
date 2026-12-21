use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    pin::Pin,
    sync::{Arc, RwLock},
    task::{Context, Poll},
};

use rustls::ServerConfig;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};
use tokio_rustls::server::TlsStream;

pub type SharedServerConfig = Arc<ServerConfig>;

#[derive(Clone)]
pub struct TlsAcceptor {
    config: Arc<RwLock<SharedServerConfig>>,
}

impl TlsAcceptor {
    pub fn new(config: SharedServerConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
        }
    }

    pub fn reload(&self, config: SharedServerConfig) {
        *self.config.write().expect("TLS config lock poisoned") = config;
    }

    pub async fn accept(&self, stream: TcpStream) -> io::Result<TlsStream<TcpStream>> {
        let config = self
            .config
            .read()
            .expect("TLS config lock poisoned")
            .clone();
        tokio_rustls::TlsAcceptor::from(config).accept(stream).await
    }
}

pub fn load_server_config(cert_path: &Path, key_path: &Path) -> io::Result<SharedServerConfig> {
    let cert_file = File::open(cert_path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "cannot read TLS certificate {}: {error}",
                cert_path.display()
            ),
        )
    })?;
    let certificates =
        rustls_pemfile::certs(&mut BufReader::new(cert_file)).collect::<Result<Vec<_>, _>>()?;
    if certificates.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "TLS certificate file does not contain a certificate",
        ));
    }

    let key_file = File::open(key_path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "cannot read TLS private key {}: {error}",
                key_path.display()
            ),
        )
    })?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(key_file))?
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "TLS private key is missing"))?;

    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

    Ok(Arc::new(config))
}

pub fn acceptor(config: SharedServerConfig) -> TlsAcceptor {
    TlsAcceptor::new(config)
}

pub enum ConnectionStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    Closed,
}

impl ConnectionStream {
    pub fn is_tls(&self) -> bool {
        matches!(self, Self::Tls(_))
    }

    pub async fn accept_tls(stream: TcpStream, acceptor: &TlsAcceptor) -> io::Result<Self> {
        acceptor
            .accept(stream)
            .await
            .map(|stream| Self::Tls(Box::new(stream)))
    }

    pub async fn upgrade(self, acceptor: &TlsAcceptor) -> io::Result<Self> {
        match self {
            Self::Plain(stream) => acceptor
                .accept(stream)
                .await
                .map(|stream| Self::Tls(Box::new(stream))),
            Self::Tls(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TLS is already active",
            )),
            Self::Closed => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "connection is closed",
            )),
        }
    }
}

impl AsyncRead for ConnectionStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_read(cx, buffer),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buffer),
            Self::Closed => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "connection is closed",
            ))),
        }
    }
}

impl AsyncWrite for ConnectionStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_write(cx, buffer),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buffer),
            Self::Closed => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "connection is closed",
            ))),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
            Self::Closed => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
            Self::Closed => Poll::Ready(Ok(())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_a_generated_certificate_and_key() {
        let directory = tempfile::tempdir().unwrap();
        let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let cert_path = directory.path().join("cert.pem");
        let key_path = directory.path().join("key.pem");
        std::fs::write(&cert_path, generated.cert.pem()).unwrap();
        std::fs::write(&key_path, generated.signing_key.serialize_pem()).unwrap();

        let config = load_server_config(&cert_path, &key_path).unwrap();
        assert!(Arc::strong_count(&config) >= 1);
    }

    #[test]
    fn reload_replaces_the_active_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let first =
            rcgen::generate_simple_self_signed(vec!["first.example.test".to_string()]).unwrap();
        let second =
            rcgen::generate_simple_self_signed(vec!["second.example.test".to_string()]).unwrap();
        let first_pem = directory.path().join("first.pem");
        let first_key = directory.path().join("first.key");
        let second_pem = directory.path().join("second.pem");
        let second_key = directory.path().join("second.key");
        std::fs::write(&first_pem, first.cert.pem()).unwrap();
        std::fs::write(&first_key, first.signing_key.serialize_pem()).unwrap();
        std::fs::write(&second_pem, second.cert.pem()).unwrap();
        std::fs::write(&second_key, second.signing_key.serialize_pem()).unwrap();

        let first_config = load_server_config(&first_pem, &first_key).unwrap();
        let second_config = load_server_config(&second_pem, &second_key).unwrap();
        let acceptor = TlsAcceptor::new(first_config);
        acceptor.reload(second_config.clone());

        let current = acceptor.config.read().unwrap();
        assert!(Arc::ptr_eq(&current, &second_config));
    }

    #[test]
    fn rejects_missing_certificate_files() {
        let directory = tempfile::tempdir().unwrap();
        let error = load_server_config(
            &directory.path().join("missing-cert.pem"),
            &directory.path().join("missing-key.pem"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
