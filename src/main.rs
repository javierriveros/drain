mod app;

fn main() {
    if std::env::args().any(|a| a == "--once") {
        println!(
            "{}",
            serde_json::to_string(&drain::power::read()).unwrap_or_default()
        );
        return;
    }
    app::run();
}
