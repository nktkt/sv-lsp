use tower_lsp::{LspService, Server};
use tracing_subscriber::{EnvFilter, fmt::writer::BoxMakeWriter};

mod backend;
mod conv;
mod workspace;

#[tokio::main]
async fn main() {
    // Logs go to stderr so they don't corrupt the stdio JSON-RPC channel.
    let writer = BoxMakeWriter::new(std::io::stderr);
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("SV_LSP_LOG").unwrap_or_else(|_| EnvFilter::new("info")))
        .with_writer(writer)
        .with_ansi(false)
        .init();

    tracing::info!("sv-lsp starting on stdio");

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::new(backend::Backend::new);
    Server::new(stdin, stdout, socket).serve(service).await;
}
