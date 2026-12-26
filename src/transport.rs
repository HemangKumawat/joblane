use axum::{
    Router,
    serve::{Listener, ListenerExt},
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
    server::TlsStream,
};

pub struct HttpsListener {
    tcp: TcpListener,
    tls: TlsAcceptor,
    pending: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
}
impl Listener for HttpsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                ready=self.pending.join_next(),if !self.pending.is_empty()=> {
                    if let Some(Ok(Some(connection)))=ready {return connection;}
                },
                connection=self.tcp.accept(),if self.pending.len()<32=> {
                    match connection {
                        Ok((tcp,peer))=> {let tls=self.tls.clone();self.pending.spawn(async move {
                            tokio::time::timeout(Duration::from_secs(3),tls.accept(tcp)).await.ok()?.ok().map(|stream|(stream,peer))
                        });},
                        Err(e)=>{eprintln!("HTTPS accept failed: {e}");tokio::time::sleep(Duration::from_millis(100)).await;},
                    }
                }
            }
        }
    }
    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.tcp.local_addr()
    }
}
pub async fn serve(
    router: Router,
    origin: &str,
    port: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    let bind: IpAddr = std::env::var("JOBLANE_BIND")
        .unwrap_or("127.0.0.1".into())
        .parse()?;
    let remote = std::env::var("JOBLANE_REMOTE_ACCESS").as_deref() == Ok("1");
    let local = std::env::var("JOBLANE_MODE").as_deref().unwrap_or("local") == "local";
    if remote && local {
        return Err("Remote access requires JOBLANE_MODE=multi and HTTPS".into());
    }
    if !bind.is_loopback() && !remote {
        return Err("Non-loopback access requires the optional remote-access setting".into());
    }
    let url = reqwest::Url::parse(origin)?;
    if !remote && !matches!(url.host_str(), Some("127.0.0.1" | "localhost")) {
        return Err("Local origin must use localhost or 127.0.0.1".into());
    }
    if url.port_or_known_default() != Some(port)
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Origin must be an exact HTTP(S) origin on the listening port".into());
    }
    let listener = TcpListener::bind((bind, port)).await?;
    if url.scheme() == "https" {
        let cert = std::env::var("JOBLANE_TLS_CERT")?;
        let key = std::env::var("JOBLANE_TLS_KEY")?;
        let tls = https(listener, &cert, &key)?;
        axum::serve(
            tls.tap_io(|_| {}),
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await?;
    } else {
        if remote || url.scheme() != "http" {
            return Err("Remote access requires HTTPS".into());
        }
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await?;
    }
    Ok(())
}

pub fn https(
    tcp: TcpListener,
    cert: &str,
    key: &str,
) -> Result<HttpsListener, Box<dyn std::error::Error>> {
    let certs = CertificateDer::pem_file_iter(cert)?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(key)?;
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(HttpsListener {
        tcp,
        tls: TlsAcceptor::from(Arc::new(config)),
        pending: JoinSet::new(),
    })
}
