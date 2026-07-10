#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use hickory_resolver::TokioResolver;
use hickory_resolver::config::{NameServerConfig, ResolverConfig};
use hickory_resolver::name_server::TokioConnectionProvider;
use hickory_resolver::proto::xfer::Protocol;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

pub struct HickoryResolver {
    inner: Arc<TokioResolver>,
}

impl HickoryResolver {
    pub fn new() -> Self {
        let mut config = ResolverConfig::new();
        for addr in ["1.1.1.1:53", "1.0.0.1:53", "8.8.8.8:53"] {
            config.add_name_server(NameServerConfig::new(
                addr.parse().expect("valid resolver addr"),
                Protocol::Tcp,
            ));
        }
        let resolver =
            TokioResolver::builder_with_config(config, TokioConnectionProvider::default()).build();
        Self {
            inner: Arc::new(resolver),
        }
    }
}

impl Resolve for HickoryResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let resolver = self.inner.clone();
        Box::pin(async move {
            let lookup = resolver.lookup_ip(name.as_str()).await?;
            let addrs: Addrs = Box::new(lookup.into_iter().map(|ip| SocketAddr::new(ip, 0)));
            Ok(addrs)
        })
    }
}
