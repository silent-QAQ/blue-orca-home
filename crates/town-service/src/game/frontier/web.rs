use axum::{Router, http::header::CONTENT_TYPE, response::Html, routing::get};

pub(super) fn routes() -> Router<super::Game> {
    Router::new()
        .route("/", get(|| async { Html(include_str!("web/index.html")) }))
        .route(
            "/town.css",
            get(|| async {
                (
                    [(CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("web/style.css"),
                )
            }),
        )
        .route(
            "/town.js",
            get(|| async {
                (
                    [(CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    concat!(
                        "(() => {\n",
                        include_str!("web/app.js"),
                        "\n",
                        include_str!("web/world.js"),
                        "\n",
                        include_str!("web/studio.js"),
                        "\n",
                        include_str!("web/industry.js"),
                        "\n",
                        include_str!("web/settlement.js"),
                        "\n",
                        include_str!("web/social.js"),
                        "\n",
                        include_str!("web/community.js"),
                        "\nstart();\n})();"
                    ),
                )
            }),
        )
}
