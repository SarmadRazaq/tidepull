//! Manual check: `cargo run -p dm-engine --example https_probe -- <url>`
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
fn main() {
    let url = std::env::args().nth(1).expect("url");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    match agent.get(&url).header("Range", "bytes=0-99").call() {
        Ok(mut r) => {
            let n = r.body_mut().read_to_vec().unwrap().len();
            println!(
                "{} {:?} body={n}",
                r.status(),
                r.headers().get("content-range")
            )
        }
        Err(e) => println!("ERR {e}"),
    }
}
