use axum::{Router, http::header, response::Html, routing::get};

// Both binaries embed the same client. The console never loads scripts from the game host.
pub fn routes<S: Clone + Send + Sync + 'static>(entry: &'static str) -> Router<S> {
    const JS: &str = "text/javascript; charset=utf-8";
    Router::new()
        .route(entry, get(|| async { Html(include_str!("index.html")) }))
        .route(
            "/game.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, JS)],
                    concat!(
                        include_str!("game.js"),
                        "\n;",
                        include_str!("coop.js"),
                        "\n;",
                        include_str!("community.js"),
                        "\n;",
                        include_str!("market.js")
                    ),
                )
            }),
        )
        .route(
            "/resident-default.png",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "image/png"),
                        (header::CACHE_CONTROL, "public, max-age=86400"),
                    ],
                    include_bytes!("../../../../assets/town/resident-default.png").as_slice(),
                )
            }),
        )
}
