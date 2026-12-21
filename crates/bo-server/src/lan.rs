//! Explicit opt-in TLS transport. The listener and TLS configuration stay together.
use super::{Vault, change_login, console};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use std::{
    fs::File,
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    task::{JoinSet, spawn_blocking},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self, ServerConfig,
        client::verify_server_name,
        pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
        server::ParsedCertificate,
    },
};
use zeroize::Zeroizing;

const TLS_ERROR: &str = "无法加载 TLS 证书和私钥，请检查 PEM 格式、权限及配对关系";
const MAX_CONNECTIONS: usize = 32;

fn read_pem(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    const LIMIT: u64 = 256 * 1024;
    let mut data = Zeroizing::new(Vec::new());
    let file = File::open(path).map_err(|_| io::Error::other(TLS_ERROR))?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= LIMIT)
    {
        return Err(io::Error::other(TLS_ERROR));
    }
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| io::Error::other(TLS_ERROR))?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other(TLS_ERROR));
    }
    Ok(data)
}

fn configure(ip: Ipv4Addr, cert: &Path, key: &Path) -> io::Result<TlsAcceptor> {
    let certs = CertificateDer::pem_slice_iter(&read_pem(cert)?)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| io::Error::other(TLS_ERROR))?;
    let leaf = certs.first().ok_or_else(|| io::Error::other(TLS_ERROR))?;
    let parsed = ParsedCertificate::try_from(leaf).map_err(|_| io::Error::other(TLS_ERROR))?;
    verify_server_name(&parsed, &ServerName::from(ip))
        .map_err(|_| io::Error::other("证书的 IP 主题备用名称与指定的局域网地址不匹配"))?;
    let key =
        PrivateKeyDer::from_pem_slice(&read_pem(key)?).map_err(|_| io::Error::other(TLS_ERROR))?;
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| io::Error::other(TLS_ERROR))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|_| io::Error::other(TLS_ERROR))?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

pub struct LanServer {
    listener: TcpListener,
    tls: TlsAcceptor,
    dir: PathBuf,
}

impl LanServer {
    pub async fn bind(
        dir: PathBuf,
        ip: Ipv4Addr,
        port: u16,
        cert: PathBuf,
        key: PathBuf,
    ) -> io::Result<Self> {
        if !ip.is_private() {
            return Err(io::Error::other("请指定本机网卡的 IPv4 私网地址"));
        }
        let (dir, tls) = spawn_blocking(move || {
            if !Vault::provisioned(&dir) {
                return Err(io::Error::other(
                    "请先用本机控制台设置口令，再开启局域网访问",
                ));
            }
            configure(ip, &cert, &key).map(|tls| (dir, tls))
        })
        .await
        .map_err(|_| io::Error::other(TLS_ERROR))??;
        let listener = TcpListener::bind((ip, port)).await?;
        Ok(Self { listener, tls, dir })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self, shutdown: impl Future<Output = ()> + Send) -> io::Result<()> {
        let (app, state) = console(self.local_addr()?, self.dir, true);
        let mut connections = JoinSet::new();
        tokio::pin!(shutdown);
        let result = loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => break Ok(()),
                _ = connections.join_next(), if !connections.is_empty() => (),
                incoming = self.listener.accept() => {
                    let (socket, peer) = match incoming {
                        Ok(pair) => pair,
                        Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => continue,
                        Err(e) => break Err(e),
                    };
                    if connections.len() >= MAX_CONNECTIONS
                        || !matches!(peer.ip(), IpAddr::V4(ip) if ip.is_private())
                    {
                        continue;
                    }
                    let tls = self.tls.clone();
                    let service = TowerToHyperService::new(app.clone());
                    connections.spawn(async move {
                        let Ok(Ok(stream)) = timeout(Duration::from_secs(8), tls.accept(socket)).await else {
                            return;
                        };
                        let mut http = http1::Builder::new();
                        http.timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(10))
                            .max_buf_size(32 * 1024)
                            .keep_alive(false);
                        let _ = http.serve_connection(TokioIo::new(stream), service).await;
                    });
                }
            }
        };
        state.closing.store(true, Ordering::Release);
        connections.shutdown().await;
        let _ = change_login(state, None, None).await;
        result
    }
}
