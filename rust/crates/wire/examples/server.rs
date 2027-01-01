//! The server of the tests, for real clients: `server [ADDRESS] [SOCKET]`. With `FLAVOR=mariadb`
//! in the environment it speaks as MariaDB does.

#[path = "../tests/toy/mod.rs"]
mod toy;

use fundb_wire::{Link, SocketFile};
use std::error::Error;
use tokio::net::TcpListener;

fn main() -> Result<(), Box<dyn Error>> {
    // As many threads as asked for, to compare on a machine that does other work, too.
    let threads = std::env::var("THREADS").ok().and_then(|n| n.parse().ok());
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    if let Some(n) = threads {
        runtime.worker_threads(n);
    }
    runtime.enable_all().build()?.block_on(run())
}

async fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let address = args.next().unwrap_or("127.0.0.1:14400".into());
    let config = match std::env::var("FLAVOR").as_deref() {
        Ok("mariadb") => toy::mariadb(),
        _ => toy::config(),
    };
    let world = toy::World::new(config);
    if let Some(path) = args.next() {
        let (socket, world) = (SocketFile::listen(path.as_ref(), 0o666)?, world.clone());
        tokio::spawn(async move {
            while let Ok(link) = socket.accept().await {
                tokio::spawn(world.clone().serve(link));
            }
        });
    }
    let listener = TcpListener::bind(&address).await?;
    println!("listening on {address}");
    loop {
        // Such as too many open files, or a client that has left again.
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        };
        if let Ok(link) = Link::tcp(stream) {
            tokio::spawn(world.clone().serve(link));
        }
    }
}
