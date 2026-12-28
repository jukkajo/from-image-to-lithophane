use litho_core::LithoParams;

fn main() {
    if let Err(err) = LithoParams::default().validate() {
        eprintln!("configuration error: {err}");
        std::process::exit(1);
    }
    println!("litho-app ready (core types initialized)");
}
