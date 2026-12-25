//! Name lookups through the interface. The system's resolver may ask over any interface,
//! so a bound [`Net`] never uses it.

use apitorrent_text::text;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use hickory_resolver::Resolver;
use hickory_resolver::config::{
    LookupIpStrategy, NameServerConfig, ResolveHosts, ResolverConfig, ResolverOpts,
};
use hickory_resolver::net::runtime::iocompat::AsyncIoTokioAsStd;
use hickory_resolver::net::runtime::{DnsUdpSocket, RuntimeProvider, TokioHandle, TokioTime};
use tokio::net::UdpSocket;

use crate::{Connection, Datagrams, Link, Net};

/// How long one server has to answer, and a connection to it to open.
const TIMEOUT: Duration = Duration::from_secs(4);

/// Opens the resolver's sockets on the interface.
#[derive(Clone)]
pub(crate) struct Provider {
    net: Net,
    tasks: TokioHandle,
}

impl RuntimeProvider for Provider {
    type Handle = TokioHandle;
    type Timer = TokioTime;
    type Udp = Datagrams;
    type Tcp = AsyncIoTokioAsStd<Connection>;

    fn create_handle(&self) -> Self::Handle {
        self.tasks.clone()
    }

    fn connect_tcp(
        &self,
        server: SocketAddr,
        _bind: Option<SocketAddr>,
        wait: Option<Duration>,
    ) -> Pin<Box<dyn Send + Future<Output = io::Result<Self::Tcp>>>> {
        let net = self.net.clone();
        Box::pin(async move {
            tokio::time::timeout(wait.unwrap_or(TIMEOUT), net.connect(server))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
                .map(AsyncIoTokioAsStd)
        })
    }

    fn bind_udp(
        &self,
        local: SocketAddr,
        server: SocketAddr,
    ) -> Pin<Box<dyn Send + Future<Output = io::Result<Self::Udp>>>> {
        let net = self.net.clone();
        Box::pin(async move { net.udp_on(server.is_ipv6(), local.port()) })
    }
}

impl DnsUdpSocket for Datagrams {
    type Time = TokioTime;

    fn poll_recv_from(
        &self,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<(usize, SocketAddr)>> {
        <UdpSocket as DnsUdpSocket>::poll_recv_from(self, cx, buf)
    }

    fn poll_send_to(
        &self,
        cx: &mut Context<'_>,
        buf: &[u8],
        target: SocketAddr,
    ) -> Poll<io::Result<usize>> {
        <UdpSocket as DnsUdpSocket>::poll_send_to(self, cx, buf, target)
    }
}

/// A resolver that asks the link's servers.
#[derive(Clone)]
pub(crate) struct LinkResolver(Resolver<Provider>);

impl LinkResolver {
    pub(crate) fn new(net: Net, link: &Link) -> io::Result<Self> {
        let servers: Vec<NameServerConfig> = link
            .dns_servers()
            .map(NameServerConfig::udp_and_tcp)
            .collect();
        if servers.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                text!(
                    "no DNS server to ask through {interface}",
                    interface = link.interface
                ),
            ));
        }
        let mut opts = ResolverOpts::default();
        opts.timeout = TIMEOUT;
        opts.use_hosts_file = ResolveHosts::Always;
        opts.ip_strategy = match (link.v4, link.v6) {
            (Some(_), Some(_)) => LookupIpStrategy::Ipv4AndIpv6,
            (_, None) => LookupIpStrategy::Ipv4Only,
            (None, Some(_)) => LookupIpStrategy::Ipv6Only,
        };
        let provider = Provider {
            net,
            tasks: TokioHandle::default(),
        };
        Resolver::builder_with_config(ResolverConfig::from_name_servers(servers), provider)
            .with_options(opts)
            .build()
            .map(Self)
            .map_err(io::Error::other)
    }

    /// The addresses of `host`, IPv4 first: a VPN's IPv6 is often private and translated.
    pub(crate) async fn lookup(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        // Fully qualified, so no search domain is ever added.
        let name = format!("{}.", host.trim_end_matches('.'));
        let found = self
            .0
            .lookup_ip(name)
            .await
            .map_err(|e| io::Error::new(io::ErrorKind::NotFound, text!("{host}", host; e)))?;
        let mut ips: Vec<IpAddr> = found.iter().collect();
        ips.sort_by_key(IpAddr::is_ipv6);
        Ok(ips)
    }
}
