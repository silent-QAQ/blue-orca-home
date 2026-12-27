use std::{env, net::SocketAddr};
use town_service::{AppState, preview_router, router};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    if env::args().nth(1).as_deref() == Some("--check-smtp") {
        if AppState::check_smtp().await.is_err() {
            eprintln!("SMTP TLS/authentication check failed");
            std::process::exit(1);
        }
        println!("SMTP TLS/authentication check passed");
        return;
    }
    let address: SocketAddr = env::var("TOWN_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:9370".to_owned())
        .parse()
        .expect("TOWN_ADDR must be a socket address");
    let mode = env::var("TOWN_MODE").unwrap_or_else(|_| {
        if env::var_os("TOWN_DATABASE_URL").is_some() {
            "account".into()
        } else {
            "dev".into()
        }
    });
    if mode != "game-preview" && !address.ip().is_loopback() {
        eprintln!("use a TLS reverse proxy in front of the loopback listener");
        std::process::exit(1);
    }
    let app = match mode.as_str() {
        "game"
            if env::var_os("TOWN_DATABASE_URL").is_none()
                && env::var_os("TOWN_SMTP_PASSWORD").is_none() =>
        {
            town_service::game_router()
                .await
                .expect("cannot initialize game service")
        }
        "game-preview" => preview_router(),
        "account"
            if env::var_os("TOWN_DATABASE_URL").is_some()
                && env::var_os("GAME_DATABASE_URL").is_none() =>
        {
            router(
                AppState::from_env()
                    .await
                    .expect("cannot initialize account service"),
            )
        }
        "dev"
            if env::var_os("TOWN_DATABASE_URL").is_none()
                && env::var_os("GAME_DATABASE_URL").is_none() =>
        {
            router(AppState::new())
        }
        _ => {
            eprintln!("invalid TOWN_MODE or incompatible service configuration");
            std::process::exit(1);
        }
    };
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .expect("cannot bind town service");
    axum::serve(listener, app)
        .await
        .expect("town service stopped");
}
