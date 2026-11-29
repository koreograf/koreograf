#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use axum::http::StatusCode;
use proptest::prelude::*;
use proptest::test_runner::{Config as ProptestConfig, TestRunner};
use tokio::runtime::Runtime;

use common::{call_raw, call_raw_peer, Options, TestApp};

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("runtime")
}

fn peer() -> impl Strategy<Value = Option<SocketAddr>> {
    prop_oneof![
        2 => Just(None),
        4 => any::<[u8; 4]>().prop_map(|octets| {
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), 49152))
        }),
        4 => any::<[u16; 8]>().prop_map(|segments| {
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(segments)), 49152))
        }),
        2 => any::<[u8; 4]>().prop_map(|octets| {
            let mapped = Ipv6Addr::new(
                0,
                0,
                0,
                0,
                0,
                0xffff,
                u16::from_be_bytes([octets[0], octets[1]]),
                u16::from_be_bytes([octets[2], octets[3]]),
            );
            Some(SocketAddr::new(IpAddr::V6(mapped), 49152))
        }),
    ]
}

fn forwarded() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("127.0.0.1"),
        Just("::1"),
        Just("203.0.113.7"),
        Just("127.0.0.1, 203.0.113.7"),
        Just("unknown"),
    ]
}

fn token() -> impl Strategy<Value = String> {
    proptest::string::string_regex("[A-Za-z0-9]{0,20}").expect("token regex")
}

fn loopback(peer: SocketAddr) -> bool {
    match peer.ip() {
        IpAddr::V4(ip) => ip.is_loopback(),
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_loopback())
        }
    }
}

#[test]
fn metrics_without_a_token_only_answer_a_loopback_peer() {
    std::env::remove_var("KOREOGRAF_METRICS_TOKEN");
    let rt = runtime();
    let app = TestApp::boot("prop-metrics", Options::default());
    let mut runner = TestRunner::new(ProptestConfig {
        cases: 64,
        max_shrink_iters: 64,
        ..ProptestConfig::default()
    });
    let app_ref = &app;
    runner
        .run(
            &(peer(), forwarded(), token()),
            |(peer, forwarded, token)| {
                let authorization = format!("Bearer {token}");
                let headers = [
                    ("x-forwarded-for", forwarded),
                    ("x-real-ip", forwarded),
                    ("authorization", authorization.as_str()),
                ];
                let status = rt.block_on(async {
                    match peer {
                        Some(peer) => {
                            let (status, _, _) = call_raw_peer(
                                &app_ref.app,
                                "GET",
                                "/metrics",
                                peer,
                                None,
                                &headers,
                                None,
                            )
                            .await;
                            status
                        }
                        None => {
                            let (status, _, _) =
                                call_raw(&app_ref.app, "GET", "/metrics", None, &headers, None)
                                    .await;
                            status
                        }
                    }
                });
                let expected = peer.is_some_and(loopback);
                prop_assert_eq!(
                    status == StatusCode::OK,
                    expected,
                    "{:?} with {:?} {:?}",
                    peer,
                    forwarded,
                    token
                );
                Ok(())
            },
        )
        .expect("forwarded headers never grant metrics access");
}
