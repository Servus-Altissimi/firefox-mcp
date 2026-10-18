use firefox::{Broker, Server, broker, launch::Config};
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::filter::LevelFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // stdout carries the protocol; diagnostics go to stderr only.
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_ansi(false).with_max_level(LevelFilter::WARN).init();
    let config = Config::from_env()?;
    if std::env::args().nth(1).as_deref() == Some("broker") {
        // The server that spawned this broker reports its last stderr line, so print the plain message.
        if let Err(e) = broker::run(config).await {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    Server::new(Broker::new(config, std::env::current_exe()?)).serve(stdio()).await?.waiting().await?;
    Ok(())
}
