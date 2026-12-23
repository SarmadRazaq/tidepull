//! `cargo run -p dm-testserver [-- --port N] [--proxy-auth USER:PASSWORD]`
use std::io::Write;

fn main() {
    let mut port = 0;
    let mut proxy = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let v = args.next();
        match (a.as_str(), v) {
            ("--port", Some(v)) if v.parse::<u16>().is_ok() => port = v.parse().unwrap_or(0),
            ("--proxy-auth", Some(v)) if v.contains(':') => {
                proxy = v.split_once(':').map(|(u, p)| (u.into(), p.into()))
            }
            _ => {
                eprintln!("usage: dm-testserver [--port N] [--proxy-auth USER:PASSWORD]");
                std::process::exit(2);
            }
        }
    }
    let server = match dm_testserver::TestServer::on_port(port) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot listen: {e}");
            std::process::exit(1);
        }
    };
    server.enable_proxy(proxy);
    // The first line is just the base URL, for scripts.
    println!("{}", server.base());
    println!("{}", dm_testserver::index(server.port() as u64));
    let _ = std::io::stdout().flush();
    loop {
        std::thread::park();
    }
}
